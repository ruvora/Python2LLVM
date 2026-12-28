use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use rustpython_parser::ast;
use rustpython_parser::ast::Ranged;

use crate::frontend::{self, Diagnostic, Program};

#[derive(Clone, Debug)]
pub struct ModuleInfo {
    pub name: String,
    pub filename: String,
    pub source: String,
    pub symbols: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceLocation {
    pub filename: String,
    pub offset: u32,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug)]
struct SourceSegment {
    generated_start: u32,
    generated_end: u32,
    file: usize,
    original_start: u32,
    original_end: u32,
    copied: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SourceMap {
    files: Vec<ModuleInfo>,
    segments: Vec<SourceSegment>,
}

impl SourceMap {
    pub fn resolve(&self, offset: u32) -> Option<SourceLocation> {
        let index = self
            .segments
            .partition_point(|segment| segment.generated_start <= offset);
        let segment = self.segments.get(index.checked_sub(1)?)?;
        if offset > segment.generated_end {
            return None;
        }
        let file = self.files.get(segment.file)?;
        let original_offset = if segment.copied {
            segment.original_start
                + (offset - segment.generated_start)
                    .min(segment.original_end - segment.original_start)
        } else {
            segment.original_start
        };
        let (line, column) = line_column(&file.source, original_offset);
        Some(SourceLocation {
            filename: file.filename.clone(),
            offset: original_offset,
            line,
            column,
        })
    }

    pub fn remap_diagnostic(&self, diagnostic: &Diagnostic) -> Diagnostic {
        let mut result = diagnostic.clone();
        if let Some(location) = self.resolve(diagnostic.offset) {
            result.filename = location.filename;
            result.offset = location.offset;
            result.line = location.line;
            result.column = location.column;
        }
        let mut symbols = self
            .files
            .iter()
            .flat_map(|file| file.symbols.iter())
            .map(|(original, generated)| (generated.as_str(), original.as_str()))
            .collect::<Vec<_>>();
        symbols.sort_by_key(|(generated, _)| std::cmp::Reverse(generated.len()));
        for (generated, original) in symbols {
            result.message = result.message.replace(generated, original);
        }
        result
    }

    pub fn files(&self) -> &[ModuleInfo] {
        &self.files
    }
}

#[derive(Clone, Debug)]
pub struct LoadedProject {
    pub source: String,
    pub filename: String,
    pub modules: Vec<ModuleInfo>,
    pub source_map: SourceMap,
    pub sdk: crate::sdk::Registry,
    pub runtime_modules: bool,
    pub entry_id: u32,
}

impl LoadedProject {
    pub fn analyze(&self) -> Result<Program, Vec<Diagnostic>> {
        frontend::analyze_with_sdk(&self.source, &self.filename, &self.sdk)
            .map(|mut program| {
                for class in program.exception_classes.values_mut() {
                    if let Some(original) = self.modules.iter().find_map(|module| {
                        module.symbols.iter().find_map(|(original, generated)| {
                            (generated == &class.name).then_some(original)
                        })
                    }) {
                        class.display_name = original.clone();
                    }
                }
                if self.runtime_modules {
                    for (id, module) in self.modules.iter().enumerate() {
                        let body = program
                            .body
                            .iter()
                            .filter(|statement| {
                                self.source_map
                                    .resolve(program.source_offset(statement.start().into()))
                                    .is_some_and(|location| location.filename == module.filename)
                            })
                            .cloned()
                            .collect::<Vec<_>>();
                        let mut declarations = Vec::new();
                        module_declarations(&body, &mut declarations);
                        let functions = declarations
                            .iter()
                            .filter_map(|statement| match statement {
                                ast::Stmt::FunctionDef(f) => Some(f.name.to_string()),
                                ast::Stmt::AsyncFunctionDef(f) => Some(f.name.to_string()),
                                _ => None,
                            })
                            .collect();
                        let classes = declarations
                            .iter()
                            .filter_map(|statement| match statement {
                                ast::Stmt::ClassDef(c) => Some(c.name.to_string()),
                                _ => None,
                            })
                            .collect();
                        let prefix = format!("_pyrust_module_{id}_");
                        let mut globals = program
                            .globals
                            .keys()
                            .filter(|name| name.starts_with(&prefix))
                            .cloned()
                            .collect::<BTreeSet<_>>();
                        for info in program
                            .exception_classes
                            .values()
                            .filter(|info| info.name.starts_with(&prefix))
                        {
                            globals.insert(info.flag.clone());
                            for name in program.globals.keys().filter(|name| {
                                name.starts_with(&format!(
                                    "_pyrust_exception_field_default_{}_",
                                    info.name
                                )) || name.starts_with(&format!(
                                    "_pyrust_exception_method_default_{}_",
                                    info.name
                                ))
                            }) {
                                globals.insert(name.clone());
                            }
                        }
                        for name in program.globals.keys().filter(|name| {
                            name.starts_with(&format!("_pyrust_generic_defined_{prefix}"))
                        }) {
                            globals.insert(name.clone());
                        }
                        let state = format!("_pyrust_module_state_{id}");
                        program
                            .globals
                            .insert(state.clone(), crate::types::Type::ModuleState);
                        program.module_initializers.insert(
                            id as u32,
                            frontend::ModuleInitializer {
                                name: module.name.clone(),
                                body,
                                globals,
                                functions,
                                classes,
                                state,
                            },
                        );
                    }
                    program.entry_module = Some(self.entry_id);
                }
                program.source_map = Some(self.source_map.clone());
                program
            })
            .map_err(|diagnostics| {
                diagnostics
                    .iter()
                    .map(|diagnostic| self.source_map.remap_diagnostic(diagnostic))
                    .collect()
            })
    }
}

#[derive(Clone, Debug)]
enum Binding {
    Symbol { module: usize, name: String },
    Module { name: String },
    NativeSymbol { name: String },
    NativeModule { name: String },
}

#[derive(Clone, Debug)]
struct ImportSite {
    start: u32,
    end: u32,
    dependencies: Vec<usize>,
    actions: Vec<ImportAction>,
}

#[derive(Clone, Debug)]
struct ImportAction {
    source: Binding,
    module: String,
    name: String,
    bound: Option<String>,
    annotation: Option<(usize, ast::Expr)>,
    offset: u32,
    epoch: Option<(String, usize, bool)>,
    after: usize,
}

#[derive(Clone)]
struct Module {
    name: String,
    path: PathBuf,
    source: String,
    body: ast::Suite,
    package: bool,
    bindings: BTreeMap<String, Binding>,
    imports: Vec<ImportSite>,
    snapshot_sources: BTreeMap<String, Binding>,
    local_imports: Vec<LocalImports>,
    guarded_aliases: Vec<GuardedAlias>,
}

#[derive(Clone)]
struct GuardedAlias {
    scope: Option<(u32, u32)>,
    name: String,
    epoch: String,
}

#[derive(Clone)]
struct LocalImports {
    start: u32,
    end: u32,
    bindings: BTreeMap<String, Binding>,
}

#[derive(Clone, Debug)]
struct Replacement {
    start: u32,
    end: u32,
    text: String,
}

#[derive(Clone)]
struct ScopeRegion {
    start: u32,
    end: u32,
    locals: BTreeSet<String>,
    class: bool,
    bound_at: BTreeMap<String, u32>,
}

// Recursive module preparation must leave room for parsing the next source on
// Windows' 1 MiB main stack. Cached imports, including legal cycles, do not add
// another active module. An iterative loader will remove this temporary limit.
const MAX_ACTIVE_IMPORTS: usize = 32;

struct Loader {
    root: PathBuf,
    source_inventory: Option<crate::package_sources::SourceInventory>,
    source_snapshots: RefCell<BTreeMap<PathBuf, String>>,
    modules: Vec<Module>,
    module_ids: BTreeMap<String, usize>,
    path_ids: BTreeMap<PathBuf, usize>,
    visiting: Vec<usize>,
    import_depth_exceeded: bool,
    diagnostics: Vec<Diagnostic>,
    sdk: crate::sdk::Registry,
    active_import_scope: Option<(u32, u32)>,
    runtime_modules: bool,
}

pub fn load_project(entry: &Path) -> Result<LoadedProject, Vec<Diagnostic>> {
    load_project_impl(entry, None)
}

pub fn load_project_with_sources(
    entry: &Path,
    inventory: crate::package_sources::SourceInventory,
) -> Result<LoadedProject, Vec<Diagnostic>> {
    load_project_impl(entry, Some(inventory))
}

fn load_project_impl(
    entry: &Path,
    source_inventory: Option<crate::package_sources::SourceInventory>,
) -> Result<LoadedProject, Vec<Diagnostic>> {
    let entry = fs::canonicalize(entry).map_err(|error| {
        vec![path_diagnostic(
            entry,
            format!("cannot open entry file: {error}"),
        )]
    })?;
    if entry.extension().and_then(|extension| extension.to_str()) != Some("py") {
        return Err(vec![path_diagnostic(
            &entry,
            "entry point must be a .py implementation file".into(),
        )]);
    }
    let mut root = entry.parent().unwrap_or(Path::new(".")).to_path_buf();
    while root.join("__init__.py").is_file() {
        let Some(parent) = root.parent() else {
            break;
        };
        root = parent.to_path_buf();
    }
    let entry_name = module_name(&root, &entry);
    let sdk = crate::sdk::Registry::load_project(&root)
        .map_err(|error| vec![path_diagnostic(&root.join("pyrustc-sdk.json"), error)])?;
    let mut loader = Loader {
        root,
        source_inventory,
        source_snapshots: RefCell::new(BTreeMap::new()),
        modules: Vec::new(),
        module_ids: BTreeMap::new(),
        path_ids: BTreeMap::new(),
        visiting: Vec::new(),
        import_depth_exceeded: false,
        diagnostics: Vec::new(),
        sdk,
        active_import_scope: None,
        runtime_modules: false,
    };
    let Some(entry_id) = loader.load_module(&entry_name, Some(&entry), None) else {
        return Err(loader.diagnostics);
    };
    if !loader.diagnostics.is_empty() {
        return Err(loader.diagnostics);
    }
    let modules = loader
        .modules
        .iter()
        .enumerate()
        .map(|(id, module)| ModuleInfo {
            name: module.name.clone(),
            filename: module.path.to_string_lossy().into_owned(),
            source: module.source.clone(),
            symbols: module
                .bindings
                .iter()
                .filter_map(|(name, binding)| match binding {
                    Binding::Symbol {
                        module: owner,
                        name: original,
                    } if *owner == id => Some((name.clone(), mangled(*owner, original))),
                    _ => None,
                })
                .collect(),
        })
        .collect::<Vec<_>>();
    let mut replacements = Vec::new();
    for id in 0..loader.modules.len() {
        replacements.push(loader.replacements(id, id == entry_id));
    }
    if !loader.diagnostics.is_empty() {
        return Err(loader.diagnostics);
    }
    let mut output = Output {
        source: String::new(),
        source_map: SourceMap {
            files: modules.clone(),
            segments: Vec::new(),
        },
        emitted: BTreeSet::new(),
    };
    if loader.runtime_modules {
        for id in 0..loader.modules.len() {
            output.emit_runtime_module(id, &loader.modules, &replacements);
        }
    } else {
        output.emit_module(entry_id, &loader.modules, &replacements);
    }
    Ok(LoadedProject {
        source: output.source,
        filename: entry.to_string_lossy().into_owned(),
        modules,
        source_map: output.source_map,
        sdk: loader.sdk,
        runtime_modules: loader.runtime_modules,
        entry_id: entry_id as u32,
    })
}

impl Loader {
    fn value_annotation(
        &self,
        binding: &Binding,
        visiting: &mut BTreeSet<(usize, String)>,
    ) -> Option<(usize, ast::Expr)> {
        let Binding::Symbol { module, name } = binding else {
            return None;
        };
        if !visiting.insert((*module, name.clone())) {
            return None;
        }
        let mut declarations = Vec::new();
        module_declarations(&self.modules[*module].body, &mut declarations);
        for statement in &declarations {
            if let ast::Stmt::AnnAssign(assignment) = statement {
                if matches!(&*assignment.target,ast::Expr::Name(target) if target.id.as_str()==name)
                {
                    return Some((*module, *assignment.annotation.clone()));
                }
            }
        }
        self.modules[*module]
            .snapshot_sources
            .get(name)
            .and_then(|binding| self.value_annotation(binding, visiting))
    }

    fn module_value_binding(
        &self,
        binding: &Binding,
        attributes: &[String],
    ) -> Option<(usize, String, Vec<String>)> {
        match binding {
            Binding::Module { name } => {
                let (first, rest) = attributes.split_first()?;
                let module = *self.module_ids.get(name)?;
                if let Some(binding) = self.modules[module].bindings.get(first) {
                    self.module_value_binding(binding, rest)
                } else {
                    let child = format!("{name}.{first}");
                    self.module_value_binding(&Binding::Module { name: child }, rest)
                }
            }
            Binding::Symbol { module, name }
                if self
                    .value_annotation(binding, &mut BTreeSet::new())
                    .is_some() =>
            {
                Some((*module, name.clone(), attributes.to_vec()))
            }
            _ => None,
        }
    }

    fn error(&mut self, module: usize, offset: u32, message: impl Into<String>) {
        let file = &self.modules[module];
        self.diagnostics.push(source_diagnostic(
            &file.path,
            &file.source,
            offset,
            message.into(),
        ));
    }

    fn locate(&self, name: &str) -> Result<PathBuf, String> {
        let Some(inventory) = &self.source_inventory else {
            return self.locate_project(name);
        };
        let selected = inventory
            .resolve_with_preceding_roots(name, [self.root.clone()])
            .map_err(|error| error.to_string())?;
        if selected.root == self.root {
            return Ok(selected.path);
        }
        let (module, source) = inventory.read_module(name)?;
        if module.path != selected.path
            || module.root != selected.root
            || module.kind != selected.kind
        {
            return Err(format!(
                "module '{name}' changed provider during source resolution"
            ));
        }
        self.source_snapshots
            .borrow_mut()
            .insert(module.path.clone(), source);
        Ok(module.path)
    }

    fn locate_project(&self, name: &str) -> Result<PathBuf, String> {
        let components = name.split('.').collect::<Vec<_>>();
        if components.is_empty()
            || components.iter().any(|component| {
                component.is_empty()
                    || !component
                        .chars()
                        .all(|character| character == '_' || character.is_alphanumeric())
            })
        {
            return Err(format!("invalid project module name '{name}'"));
        }
        let path = components
            .iter()
            .fold(self.root.clone(), |path, component| path.join(component));
        let implementation = path.with_extension("py");
        let package = path.join("__init__.py");
        let found = if implementation.is_file() {
            implementation
        } else if package.is_file() {
            package
        } else if path.is_dir() {
            path
        } else if path.with_extension("pyi").is_file() || path.join("__init__.pyi").is_file() {
            return Err(format!(
                "module '{name}' has a .pyi interface but no .py implementation"
            ));
        } else {
            return Err(format!(
                "project module '{name}' was not found under {}",
                self.root.display()
            ));
        };
        let canonical = fs::canonicalize(found).map_err(|error| error.to_string())?;
        if !canonical.starts_with(&self.root) {
            return Err(format!("module '{name}' resolves outside the project root"));
        }
        Ok(canonical)
    }

    /// Optional builtins fill genuinely missing modules. A stub, namespace,
    /// broken link or inaccessible candidate must retain its project error.
    fn project_module_missing(&self, name: &str) -> bool {
        if name.split('.').any(|part| {
            part.is_empty() || !part.chars().all(|ch| ch == '_' || ch.is_alphanumeric())
        }) {
            return false;
        }
        let path = name
            .split('.')
            .fold(self.root.clone(), |path, part| path.join(part));
        [
            path.clone(),
            path.with_extension("py"),
            path.with_extension("pyi"),
            path.join("__init__.py"),
            path.join("__init__.pyi"),
        ]
        .iter()
        .all(|path| {
            matches!(fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        })
    }

    fn optional_module_missing(&self, name: &str) -> bool {
        match &self.source_inventory {
            Some(inventory) => matches!(
                inventory.resolve_with_preceding_roots(name, [self.root.clone()]),
                Err(crate::package_sources::InventoryResolveError::Source(
                    crate::package_sources::ResolveError::Missing { .. }
                ))
            ),
            None => self.project_module_missing(name),
        }
    }

    fn load_module(
        &mut self,
        name: &str,
        entry: Option<&Path>,
        origin: Option<(usize, u32)>,
    ) -> Option<usize> {
        if self.import_depth_exceeded {
            return None;
        }
        let path = match entry
            .map(Path::to_path_buf)
            .map(Ok)
            .unwrap_or_else(|| self.locate(name))
        {
            Ok(path) => path,
            Err(message) => {
                if let Some((module, offset)) = origin {
                    self.error(module, offset, message);
                }
                return None;
            }
        };
        if let Some(id) = self.path_ids.get(&path).copied() {
            self.module_ids.insert(name.to_owned(), id);
            return Some(id);
        }
        if self.visiting.len() >= MAX_ACTIVE_IMPORTS {
            let mut chain = self
                .visiting
                .iter()
                .map(|id| self.modules[*id].name.as_str())
                .collect::<Vec<_>>();
            chain.push(name);
            let message = format!(
                "import depth limit ({MAX_ACTIVE_IMPORTS} active modules) exceeded while loading '{name}'; import chain: {}. Deeper source graphs require the planned iterative module loader",
                chain.join(" -> ")
            );
            if let Some((module, offset)) = origin {
                self.error(module, offset, message);
            } else {
                self.diagnostics.push(path_diagnostic(&path, message));
            }
            self.import_depth_exceeded = true;
            return None;
        }
        // Keep the guard above the large import-processing frame, so rejecting
        // one more dependency does not first reserve that frame on the stack.
        self.load_module_source(name, path, origin)
    }

    fn load_module_source(
        &mut self,
        name: &str,
        path: PathBuf,
        origin: Option<(usize, u32)>,
    ) -> Option<usize> {
        let source = if let Some(source) = self.source_snapshots.borrow_mut().remove(&path) {
            source
        } else if path.is_dir() {
            String::new()
        } else {
            match fs::read_to_string(&path) {
                Ok(source) => source,
                Err(error) => {
                    if let Some((module, offset)) = origin {
                        self.error(
                            module,
                            offset,
                            format!("cannot read module '{name}': {error}"),
                        );
                    } else {
                        self.diagnostics.push(path_diagnostic(
                            &path,
                            format!("cannot read entry file: {error}"),
                        ));
                    }
                    return None;
                }
            }
        };
        let body = match crate::parsing::parse_suite(&source, &path.to_string_lossy()) {
            Ok(body) => body,
            Err(error) => {
                self.diagnostics.push(source_diagnostic(
                    &path,
                    &source,
                    error.offset.into(),
                    error.to_string(),
                ));
                return None;
            }
        };
        let id = self.modules.len();
        let mut names = BTreeSet::new();
        declared_names(&body, &mut names);
        let bindings = names
            .into_iter()
            .map(|name| (name.clone(), Binding::Symbol { module: id, name }))
            .collect();
        let package = path.is_dir() || path.file_name().is_some_and(|name| name == "__init__.py");
        self.modules.push(Module {
            name: name.to_owned(),
            path: path.clone(),
            source,
            body: body.clone(),
            package,
            bindings,
            imports: Vec::new(),
            snapshot_sources: BTreeMap::new(),
            local_imports: Vec::new(),
            guarded_aliases: Vec::new(),
        });
        self.path_ids.insert(path, id);
        self.module_ids.insert(name.to_owned(), id);
        self.visiting.push(id);
        let mut imports = Vec::new();
        collect_import_sites(&body, None, &mut imports);
        let previous_scope = self.active_import_scope;
        for (statement, import_scope, nested) in imports {
            if self.import_depth_exceeded {
                break;
            }
            self.active_import_scope = import_scope;
            self.runtime_modules |= nested;
            // Resolve project shadowing before selecting optional native code.
            let mut optional = Vec::new();
            match &statement {
                ast::Stmt::Import(import) => {
                    optional.extend(import.names.iter().map(|a| a.name.to_string()))
                }
                ast::Stmt::ImportFrom(import)
                    if import.level.map(|n| n.to_u32()).unwrap_or(0) == 0 =>
                {
                    if let Some(module) = &import.module {
                        optional.push(module.to_string());
                        if module.as_str() == "pyrustc" {
                            optional
                                .extend(import.names.iter().map(|a| format!("pyrustc.{}", a.name)));
                        }
                    }
                }
                _ => {}
            }
            for module in optional {
                if matches!(module.as_str(), "pyrustc.http" | "pyrust_sqlite")
                    && self.optional_module_missing(&module)
                    && self.optional_module_missing(module.split('.').next().unwrap())
                {
                    if let Err(message) = crate::builtin_sdk::register(&mut self.sdk, &module) {
                        self.error(id, statement.start().into(), message);
                    }
                }
            }
            match &statement {
                ast::Stmt::Import(import) => {
                    let mut dependencies = Vec::new();
                    let mut actions = Vec::new();
                    for alias in &import.names {
                        let imported_name = alias.name.as_str();
                        if self.native_request(imported_name) {
                            let (bound, native_name) = if let Some(alias) = &alias.asname {
                                (alias.to_string(), imported_name.to_owned())
                            } else {
                                let root = imported_name.split('.').next().unwrap();
                                (root.to_owned(), root.to_owned())
                            };
                            let epoch = self.register_epoch(id, &bound, usize::MAX);
                            actions.push(ImportAction {
                                source: Binding::NativeModule {
                                    name: native_name.clone(),
                                },
                                module: native_name.clone(),
                                name: bound.clone(),
                                bound: None,
                                annotation: None,
                                offset: statement.start().into(),
                                epoch: Some(epoch),
                                after: dependencies.len(),
                            });
                            self.bind_import(
                                id,
                                &bound,
                                Binding::NativeModule { name: native_name },
                                statement.start().into(),
                            );
                            continue;
                        }
                        let loaded = self.load_chain(imported_name, id, statement.start().into());
                        dependencies.extend(loaded.iter().copied());
                        if loaded.is_empty() {
                            continue;
                        }
                        let (bound, target) = match &alias.asname {
                            Some(bound) => (bound.to_string(), imported_name.to_owned()),
                            None => {
                                let first = imported_name.split('.').next().unwrap();
                                (first.to_owned(), first.to_owned())
                            }
                        };
                        let owner = self.module_ids.get(&target).copied().unwrap();
                        let epoch = self.register_epoch(id, &bound, owner);
                        actions.push(ImportAction {
                            source: Binding::Module {
                                name: target.clone(),
                            },
                            module: target.clone(),
                            name: bound.clone(),
                            bound: None,
                            annotation: None,
                            offset: statement.start().into(),
                            epoch: Some(epoch),
                            after: dependencies.len(),
                        });
                        self.bind_import(
                            id,
                            &bound,
                            Binding::Module { name: target },
                            statement.start().into(),
                        );
                    }
                    self.modules[id].imports.push(ImportSite {
                        start: statement.start().into(),
                        end: statement.end().into(),
                        dependencies,
                        actions,
                    });
                }
                ast::Stmt::ImportFrom(import)
                    if import.level.map(|level| level.to_u32()).unwrap_or(0) == 0
                        && import
                            .module
                            .as_ref()
                            .is_some_and(|name| self.native_request(name.as_str())) =>
                {
                    let mut actions = Vec::new();
                    for alias in &import.names {
                        let module_name = import.module.as_ref().unwrap().as_str();
                        match self.native_binding(module_name, alias.name.as_str()) {
                            Some(binding) => {
                                let bound =
                                    alias.asname.as_ref().unwrap_or(&alias.name).to_string();
                                let epoch = self.register_epoch(id, &bound, usize::MAX);
                                actions.push(ImportAction {
                                    source: binding.clone(),
                                    module: module_name.into(),
                                    name: alias.name.to_string(),
                                    bound: None,
                                    annotation: None,
                                    offset: alias.start().into(),
                                    epoch: Some(epoch),
                                    after: 0,
                                });
                                self.bind_import(id, &bound, binding, alias.start().into());
                            }
                            None => self.error(
                                id,
                                alias.start().into(),
                                format!(
                                    "{module_name} export '{}' is not implemented yet",
                                    alias.name
                                ),
                            ),
                        }
                    }
                    self.modules[id].imports.push(ImportSite {
                        start: statement.start().into(),
                        end: statement.end().into(),
                        dependencies: Vec::new(),
                        actions,
                    });
                }
                ast::Stmt::ImportFrom(import) if !typing_import(import) => {
                    let Some(base) = self.import_base(id, import) else {
                        continue;
                    };
                    let mut dependencies = self.load_chain(&base, id, statement.start().into());
                    let Some(target_id) = dependencies.last().copied() else {
                        continue;
                    };
                    let mut actions = Vec::new();
                    for alias in &import.names {
                        if alias.name.as_str() == "*" {
                            self.error(id, alias.start().into(), "wildcard imports require an explicit export contract and are not implemented yet");
                            continue;
                        }
                        let imported = alias.name.as_str();
                        let bound = alias.asname.as_ref().unwrap_or(&alias.name).to_string();
                        let binding = self.modules[target_id]
                            .bindings
                            .get(imported)
                            .cloned()
                            .or_else(|| {
                                let child = format!("{base}.{imported}");
                                if self.locate(&child).is_ok() {
                                    let children =
                                        self.load_chain(&child, id, alias.start().into());
                                    dependencies.extend(children);
                                    Some(Binding::Module { name: child })
                                } else {
                                    None
                                }
                            });
                        if let Some(binding) = binding {
                            if let Some((owner, annotation)) =
                                self.value_annotation(&binding, &mut BTreeSet::new())
                            {
                                let user_bound = bound.clone();
                                let bound = if let Some((start, _)) = self.active_import_scope {
                                    format!("_local_{start}_{bound}")
                                } else {
                                    bound
                                };
                                let declared=self.modules[id].snapshot_sources.contains_key(&bound)||self.modules[id].body.iter().any(|statement|matches!(statement,ast::Stmt::AnnAssign(assignment) if assignment.start()<import.start()&&matches!(&*assignment.target,ast::Expr::Name(name) if name.id.as_str()==bound)));
                                actions.push(ImportAction {
                                    source: binding.clone(),
                                    module: base.clone(),
                                    name: imported.into(),
                                    bound: Some(bound.clone()),
                                    annotation: (!declared).then_some((owner, annotation)),
                                    offset: alias.start().into(),
                                    epoch: None,
                                    after: dependencies.len(),
                                });
                                self.modules[id]
                                    .snapshot_sources
                                    .insert(bound.clone(), binding);
                                self.bind_import(
                                    id,
                                    &user_bound,
                                    Binding::Symbol {
                                        module: id,
                                        name: bound.clone(),
                                    },
                                    alias.start().into(),
                                );
                            } else {
                                if let Binding::Symbol {
                                    module: source_owner,
                                    ..
                                } = &binding
                                {
                                    let epoch = self.register_epoch(id, &bound, *source_owner);
                                    actions.push(ImportAction {
                                        source: binding.clone(),
                                        module: base.clone(),
                                        name: imported.into(),
                                        bound: None,
                                        annotation: None,
                                        offset: alias.start().into(),
                                        epoch: Some(epoch),
                                        after: dependencies.len(),
                                    });
                                }
                                if let Binding::Module { name } = &binding {
                                    if let Some(owner) = self.module_ids.get(name).copied() {
                                        let epoch = self.register_epoch(id, &bound, owner);
                                        actions.push(ImportAction {
                                            source: binding.clone(),
                                            module: base.clone(),
                                            name: imported.into(),
                                            bound: None,
                                            annotation: None,
                                            offset: alias.start().into(),
                                            epoch: Some(epoch),
                                            after: dependencies.len(),
                                        });
                                    }
                                }
                                self.bind_import(id, &bound, binding, alias.start().into());
                            }
                        } else {
                            self.error(
                                id,
                                alias.start().into(),
                                format!("module '{base}' has no export '{imported}'"),
                            );
                        }
                    }
                    self.modules[id].imports.push(ImportSite {
                        start: statement.start().into(),
                        end: statement.end().into(),
                        dependencies,
                        actions,
                    });
                }
                _ => {}
            }
        }
        self.active_import_scope = previous_scope;
        self.modules[id].imports.sort_by_key(|site| site.start);
        self.visiting.pop();
        Some(id)
    }

    fn load_chain(&mut self, name: &str, origin: usize, offset: u32) -> Vec<usize> {
        let mut chain = Vec::new();
        let mut prefix = String::new();
        for component in name.split('.') {
            if !prefix.is_empty() {
                prefix.push('.');
            }
            prefix.push_str(component);
            if let Some(id) = self.module_ids.get(&prefix).copied() {
                if self.modules[id].package && self.visiting.contains(&id) {
                    if !chain.contains(&id) {
                        chain.push(id);
                    }
                    continue;
                }
            }
            if let Some(id) = self.load_module(&prefix, None, Some((origin, offset))) {
                if !chain.contains(&id) {
                    chain.push(id);
                }
            } else {
                return Vec::new();
            }
        }
        chain
    }

    fn native_request(&self, name: &str) -> bool {
        (matches!(name, "asyncio" | "pyrustc" | "pyrustc.concurrent" | "types")
            || self
                .sdk
                .modules
                .keys()
                .any(|module| module == name || module.starts_with(&format!("{name}."))))
            && self.locate(name).is_err()
            && self.locate(name.split('.').next().unwrap()).is_err()
    }

    fn native_binding(&self, module: &str, name: &str) -> Option<Binding> {
        self.sdk
            .symbol(module, name)
            .map(|name| Binding::NativeSymbol {
                name: name.to_owned(),
            })
            .or_else(|| {
                let child = format!("{module}.{name}");
                self.sdk
                    .modules
                    .keys()
                    .any(|module| module == &child || module.starts_with(&format!("{child}.")))
                    .then_some(Binding::NativeModule { name: child })
            })
            .or_else(|| native_binding(module, name))
    }

    fn import_base(&mut self, id: usize, import: &ast::StmtImportFrom) -> Option<String> {
        let level = import.level.map(|level| level.to_usize()).unwrap_or(0);
        let suffix = import
            .module
            .as_ref()
            .map(|module| module.as_str())
            .unwrap_or("");
        if level == 0 {
            return Some(suffix.to_owned());
        }
        let module = &self.modules[id];
        let mut package = module.name.split('.').collect::<Vec<_>>();
        if !module.package {
            package.pop();
        }
        if level > package.len() || package.is_empty() {
            self.error(
                id,
                import.start().into(),
                "relative import goes beyond the project package",
            );
            return None;
        }
        package.truncate(package.len() - (level - 1));
        let mut base = package.join(".");
        if !suffix.is_empty() {
            base.push('.');
            base.push_str(suffix);
        }
        Some(base)
    }

    fn register_epoch(&mut self, id: usize, bound: &str, owner: usize) -> (String, usize, bool) {
        let scope = self.active_import_scope;
        let epoch = format!(
            "_alias_epoch_{}_{}",
            scope.map(|(start, _)| start).unwrap_or(0),
            bound
        );
        if !self.modules[id]
            .guarded_aliases
            .iter()
            .any(|alias| alias.scope == scope && alias.name == bound)
        {
            self.modules[id].guarded_aliases.push(GuardedAlias {
                scope,
                name: bound.to_owned(),
                epoch: epoch.clone(),
            });
        }
        (epoch, owner, false)
    }
    fn bind_import(&mut self, id: usize, bound: &str, binding: Binding, offset: u32) {
        if let Some((start, end)) = self.active_import_scope {
            let index = self.modules[id]
                .local_imports
                .iter()
                .position(|scope| scope.start == start)
                .unwrap_or_else(|| {
                    self.modules[id].local_imports.push(LocalImports {
                        start,
                        end,
                        bindings: BTreeMap::new(),
                    });
                    self.modules[id].local_imports.len() - 1
                });
            let existing = self.modules[id].local_imports[index]
                .bindings
                .get(bound)
                .cloned();
            if existing
                .as_ref()
                .is_some_and(|existing| !same_binding(existing, &binding))
            {
                self.error(
                    id,
                    offset,
                    format!("local import '{bound}' changes its static binding"),
                );
            } else {
                self.modules[id].local_imports[index]
                    .bindings
                    .insert(bound.to_owned(), binding);
            }
            return;
        }
        if let Some(existing) = self.modules[id].bindings.get(bound) {
            if !same_binding(existing, &binding) {
                self.error(
                    id,
                    offset,
                    format!("import binding '{bound}' conflicts with another module declaration"),
                );
            }
        } else {
            self.modules[id].bindings.insert(bound.to_owned(), binding);
        }
    }

    fn replacements(&mut self, id: usize, entry: bool) -> Vec<Replacement> {
        let body = self.modules[id].body.clone();
        let mut regions = Vec::new();
        scope_regions(&body, &mut regions);
        let mut renamer = Renamer {
            loader: self,
            id,
            entry,
            regions,
            replacements: BTreeMap::new(),
            depth: 0,
            annotation_depth: 0,
            guarded_calls: BTreeSet::new(),
        };
        renamer.statements(&body);
        renamer.replacements.into_values().collect()
    }

    fn resolve_binding(&self, binding: &Binding, attributes: &[String]) -> Result<String, String> {
        let mut binding = binding.clone();
        for (index, attribute) in attributes.iter().enumerate() {
            match binding {
                Binding::NativeModule { ref name } => {
                    binding = self.native_binding(name, attribute).ok_or_else(|| {
                        format!("{name} export '{attribute}' is not implemented yet")
                    })?;
                }
                Binding::NativeSymbol { ref name } => {
                    let mut result = name.clone();
                    for remaining in &attributes[index..] {
                        result.push('.');
                        result.push_str(remaining);
                    }
                    return Ok(result);
                }
                Binding::Module { ref name } => {
                    let module_id = self
                        .module_ids
                        .get(name)
                        .copied()
                        .ok_or_else(|| format!("module '{name}' was not loaded"))?;
                    if let Some(next) = self.modules[module_id].bindings.get(attribute).cloned() {
                        binding = next;
                    } else {
                        let child_name = format!("{name}.{attribute}");
                        if self.module_ids.contains_key(&child_name) {
                            binding = Binding::Module { name: child_name };
                        } else {
                            return Err(format!("module '{name}' has no export '{attribute}'"));
                        }
                    }
                }
                Binding::Symbol { module, ref name } => {
                    let mut result = mangled(module, name);
                    for remaining in &attributes[index..] {
                        result.push('.');
                        result.push_str(remaining);
                    }
                    return Ok(result);
                }
            }
        }
        match binding {
            Binding::NativeSymbol { name } => Ok(name),
            Binding::NativeModule { name } => Err(format!(
                "native module '{name}' requires a statically known export"
            )),
            Binding::Symbol { module, name } => Ok(mangled(module, &name)),
            Binding::Module { name } => Err(format!(
                "module '{name}' must be accessed through a statically known export"
            )),
        }
    }
}

struct Output {
    source: String,
    source_map: SourceMap,
    emitted: BTreeSet<usize>,
}

impl Output {
    fn append(
        &mut self,
        text: &str,
        file: usize,
        original_start: u32,
        original_end: u32,
        copied: bool,
    ) {
        if text.is_empty() {
            return;
        }
        let start = self.source.len() as u32;
        self.source.push_str(text);
        self.source_map.segments.push(SourceSegment {
            generated_start: start,
            generated_end: self.source.len() as u32,
            file,
            original_start,
            original_end,
            copied,
        });
    }

    fn emit_module(&mut self, id: usize, modules: &[Module], replacements: &[Vec<Replacement>]) {
        if !self.emitted.insert(id) {
            return;
        }
        let module = &modules[id];
        let mut cursor = 0;
        for import in &module.imports {
            self.emit_range(id, cursor, import.start, module, &replacements[id]);
            if !self.source.is_empty() && !self.source.ends_with('\n') {
                self.append("\n", id, import.start, import.start, false);
            }
            for dependency in &import.dependencies {
                self.emit_module(*dependency, modules, replacements);
            }
            if !import
                .actions
                .iter()
                .any(|action| matches!(action.source, Binding::Symbol { .. }))
            {
                self.append("pass", id, import.start, import.end, false);
            }
            for (index, action) in import
                .actions
                .iter()
                .filter(|action| matches!(action.source, Binding::Symbol { .. }))
                .enumerate()
            {
                if index > 0 {
                    self.append("\n", id, action.offset, action.offset, false);
                }
                let Binding::Symbol {
                    module: owner,
                    name,
                } = &action.source
                else {
                    continue;
                };
                let source = mangled(*owner, name);
                if let Some(bound) = &action.bound {
                    self.append(&mangled(id, bound), id, action.offset, action.offset, false);
                    if let Some((annotation_owner, annotation)) = &action.annotation {
                        self.append(": ", id, action.offset, action.offset, false);
                        self.emit_range(
                            *annotation_owner,
                            annotation.start().into(),
                            annotation.end().into(),
                            &modules[*annotation_owner],
                            &replacements[*annotation_owner],
                        );
                    }
                    self.append(
                        &format!(
                            " = _pyrust_import_value({source:?}, {:?}, {:?})",
                            action.module, action.name
                        ),
                        id,
                        action.offset,
                        action.offset,
                        false,
                    );
                } else {
                    self.append(
                        &format!(
                            "_pyrust_check_import_symbol({source:?}, {:?}, {:?})",
                            action.module, action.name
                        ),
                        id,
                        action.offset,
                        action.offset,
                        false,
                    );
                }
            }
            cursor = import.end;
        }
        self.emit_range(
            id,
            cursor,
            module.source.len() as u32,
            module,
            &replacements[id],
        );
        if !self.source.ends_with('\n') {
            self.append(
                "\n",
                id,
                module.source.len() as u32,
                module.source.len() as u32,
                false,
            );
        }
    }

    fn emit_runtime_module(
        &mut self,
        id: usize,
        modules: &[Module],
        replacements: &[Vec<Replacement>],
    ) {
        let module = &modules[id];
        let mut cursor = 0;
        self.append(&format!("_pyrust_module_boundary({id})\n"), id, 0, 0, false);
        for alias in module
            .guarded_aliases
            .iter()
            .filter(|alias| alias.scope.is_none())
        {
            self.append(
                &format!(
                    "{}: _pyrust_ModuleEpoch = _pyrust_unbound_epoch({:?}, False)\n",
                    mangled(id, &alias.epoch),
                    alias.name
                ),
                id,
                0,
                0,
                false,
            );
        }
        for import in &module.imports {
            self.emit_range(id, cursor, import.start, module, &replacements[id]);
            let mut parts = Vec::new();
            for dependency_count in 0..=import.dependencies.len() {
                if dependency_count > 0 {
                    parts.push(format!(
                        "_pyrust_import_module({})",
                        import.dependencies[dependency_count - 1]
                    ));
                }
                for action in import
                    .actions
                    .iter()
                    .filter(|action| action.after == dependency_count)
                {
                    if let Binding::Symbol {
                        module: owner,
                        name,
                    } = &action.source
                    {
                        let source = mangled(*owner, name);
                        if let Some(bound) = &action.bound {
                            let annotation = action
                                .annotation
                                .as_ref()
                                .map(|(owner, annotation)| {
                                    let mut output = Output {
                                        source: String::new(),
                                        source_map: SourceMap::default(),
                                        emitted: BTreeSet::new(),
                                    };
                                    output.emit_range(
                                        *owner,
                                        annotation.start().into(),
                                        annotation.end().into(),
                                        &modules[*owner],
                                        &replacements[*owner],
                                    );
                                    format!(": {}", output.source)
                                })
                                .unwrap_or_default();
                            parts.push(format!(
                                "{}{annotation} = _pyrust_import_value({source:?}, {:?}, {:?})",
                                mangled(id, bound),
                                action.module,
                                action.name
                            ));
                        } else {
                            parts.push(format!(
                                "_pyrust_check_import_symbol({source:?}, {:?}, {:?})",
                                action.module, action.name
                            ));
                        }
                    }
                    if let Some((epoch, owner, declare)) = &action.epoch {
                        let value = if *owner == usize::MAX {
                            "_pyrust_native_epoch()".into()
                        } else {
                            format!("_pyrust_export_epoch({owner})")
                        };
                        parts.push(format!(
                            "{}{} = {value}",
                            mangled(id, epoch),
                            if *declare {
                                ": _pyrust_ModuleEpoch"
                            } else {
                                ""
                            }
                        ));
                    }
                }
            }
            if parts.is_empty() {
                parts.push("pass".into());
            }
            self.append(&parts.join("; "), id, import.start, import.end, false);
            cursor = import.end;
        }
        self.emit_range(
            id,
            cursor,
            module.source.len() as u32,
            module,
            &replacements[id],
        );
        if !self.source.ends_with('\n') {
            self.append(
                "\n",
                id,
                module.source.len() as u32,
                module.source.len() as u32,
                false,
            );
        }
    }

    fn emit_range(
        &mut self,
        id: usize,
        start: u32,
        end: u32,
        module: &Module,
        replacements: &[Replacement],
    ) {
        let mut cursor = start;
        for replacement in replacements
            .iter()
            .filter(|replacement| replacement.start >= start && replacement.end <= end)
        {
            if replacement.start < cursor {
                continue;
            }
            self.append(
                &module.source[cursor as usize..replacement.start as usize],
                id,
                cursor,
                replacement.start,
                true,
            );
            self.append(
                &replacement.text,
                id,
                replacement.start,
                replacement.end,
                false,
            );
            cursor = replacement.end;
        }
        self.append(
            &module.source[cursor as usize..end as usize],
            id,
            cursor,
            end,
            true,
        );
    }
}

struct Renamer<'a> {
    loader: &'a mut Loader,
    id: usize,
    entry: bool,
    regions: Vec<ScopeRegion>,
    replacements: BTreeMap<u32, Replacement>,
    depth: usize,
    annotation_depth: usize,
    guarded_calls: BTreeSet<u32>,
}

impl Renamer<'_> {
    fn class_context(&self, offset: u32) -> bool {
        self.regions
            .iter()
            .rev()
            .find(|region| region.start <= offset && offset < region.end)
            .is_some_and(|region| region.class)
    }
    fn annotation(&mut self, expression: &ast::Expr) {
        self.annotation_depth += 1;
        self.expression(expression);
        self.annotation_depth -= 1;
    }

    fn quoted_annotation(&self, source: &str, offset: u32) -> Option<String> {
        fn visit(
            renamer: &Renamer<'_>,
            expression: &ast::Expr,
            offset: u32,
            replacements: &mut Vec<Replacement>,
        ) {
            if let Some((name, path)) = attribute_path(expression) {
                if !renamer.shadowed(&name, offset) {
                    if let Some(binding) = renamer.binding(&name, offset).as_ref() {
                        if let Ok(text) = renamer.loader.resolve_binding(binding, &path) {
                            replacements.push(Replacement {
                                start: expression.start().into(),
                                end: expression.end().into(),
                                text,
                            });
                            return;
                        }
                    }
                }
            }
            match expression {
                ast::Expr::BinOp(operation) => {
                    visit(renamer, &operation.left, offset, replacements);
                    visit(renamer, &operation.right, offset, replacements);
                }
                ast::Expr::Subscript(subscript) => {
                    visit(renamer, &subscript.value, offset, replacements);
                    visit(renamer, &subscript.slice, offset, replacements);
                }
                ast::Expr::Tuple(tuple) => {
                    for item in &tuple.elts {
                        visit(renamer, item, offset, replacements);
                    }
                }
                ast::Expr::List(list) => {
                    for item in &list.elts {
                        visit(renamer, item, offset, replacements);
                    }
                }
                ast::Expr::Constant(value) => {
                    if let ast::Constant::Str(value) = &value.value {
                        if let Some(text) = renamer.quoted_annotation(value, offset) {
                            replacements.push(Replacement {
                                start: expression.start().into(),
                                end: expression.end().into(),
                                text: format!("{text:?}"),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        let expression = crate::parsing::parse_expression(source, "<forward type>").ok()?;
        let mut replacements = Vec::new();
        visit(self, &expression, offset, &mut replacements);
        replacements.sort_by_key(|replacement| replacement.start);
        let mut result = String::new();
        let mut cursor = 0;
        for replacement in replacements {
            if replacement.start < cursor {
                continue;
            }
            result.push_str(&source[cursor as usize..replacement.start as usize]);
            result.push_str(&replacement.text);
            cursor = replacement.end;
        }
        result.push_str(&source[cursor as usize..]);
        Some(result)
    }
    fn binding(&self, name: &str, offset: u32) -> Option<Binding> {
        for scope in self.loader.modules[self.id]
            .local_imports
            .iter()
            .rev()
            .filter(|scope| scope.start <= offset && offset < scope.end)
        {
            if let Some(binding) = scope.bindings.get(name) {
                return Some(binding.clone());
            }
        }
        self.loader.modules[self.id].bindings.get(name).cloned()
    }
    fn shadowed(&self, name: &str, offset: u32) -> bool {
        if self.loader.modules[self.id]
            .local_imports
            .iter()
            .any(|scope| {
                scope.start <= offset && offset < scope.end && scope.bindings.contains_key(name)
            })
        {
            return false;
        }
        let mut inside_function = false;
        for region in self
            .regions
            .iter()
            .rev()
            .filter(|region| region.start <= offset && offset < region.end)
        {
            if region.class && inside_function {
                continue;
            }
            if region.locals.contains(name) {
                if !region.class
                    || region
                        .bound_at
                        .get(name)
                        .is_some_and(|bound| *bound <= offset)
                {
                    return true;
                }
            }
            if !region.class {
                inside_function = true;
            }
        }
        false
    }

    fn replace(&mut self, start: u32, end: u32, text: String) {
        self.replacements
            .insert(start, Replacement { start, end, text });
    }

    fn declaration(&mut self, statement: &impl Ranged, keyword: &str, name: &str) {
        let start: u32 = statement.start().into();
        if self.class_context(start) {
            return;
        }
        if self.shadowed(name, start) {
            return;
        }
        let Some(binding) = self.loader.modules[self.id].bindings.get(name).cloned() else {
            return;
        };
        let Ok(replacement) = self.loader.resolve_binding(&binding, &[]) else {
            return;
        };
        let source = &self.loader.modules[self.id].source;
        let rest = &source[start as usize..];
        if let Some(keyword_position) = rest.find(keyword) {
            let after_keyword = keyword_position + keyword.len();
            if let Some(position) = rest[after_keyword..].find(name) {
                let begin = start + (after_keyword + position) as u32;
                self.replace(begin, begin + name.len() as u32, replacement);
            }
        }
    }

    fn statements(&mut self, statements: &[ast::Stmt]) {
        for statement in statements {
            self.statement(statement);
        }
    }

    fn nested(&mut self, statements: &[ast::Stmt]) {
        self.depth += 1;
        self.statements(statements);
        self.depth -= 1;
    }

    fn local_import_declarations(&mut self, start: u32, body: &[ast::Stmt]) {
        if !self.loader.runtime_modules {
            return;
        }
        let aliases = self.loader.modules[self.id]
            .guarded_aliases
            .iter()
            .filter(|alias| alias.scope.is_some_and(|(scope, _)| scope == start))
            .cloned()
            .collect::<Vec<_>>();
        if aliases.is_empty() {
            return;
        }
        let Some(first) = body.first() else {
            return;
        };
        let offset: u32 = first.start().into();
        let source = &self.loader.modules[self.id].source;
        let line_start = source[..offset as usize]
            .rfind('\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        let prefix = &source[line_start..offset as usize];
        let declarations = aliases
            .iter()
            .map(|alias| {
                format!(
                    "{}: _pyrust_ModuleEpoch = _pyrust_unbound_epoch({:?}, True)",
                    mangled(self.id, &alias.epoch),
                    alias.name
                )
            })
            .collect::<Vec<_>>();
        if prefix.chars().all(char::is_whitespace) {
            self.replace(
                line_start as u32,
                line_start as u32,
                format!("{prefix}{}\n", declarations.join(&format!("\n{prefix}"))),
            );
        } else {
            self.replace(offset, offset, format!("{}; ", declarations.join("; ")));
        }
    }
    fn function_arguments(&mut self, arguments: &ast::Arguments) {
        for argument in arguments
            .posonlyargs
            .iter()
            .chain(&arguments.args)
            .chain(&arguments.kwonlyargs)
        {
            if let Some(annotation) = &argument.def.annotation {
                self.annotation(annotation);
            }
            if let Some(default) = &argument.default {
                self.expression(default);
            }
        }
        for argument in [&arguments.vararg, &arguments.kwarg].into_iter().flatten() {
            if let Some(annotation) = &argument.annotation {
                self.annotation(annotation);
            }
        }
    }

    fn statement(&mut self, statement: &ast::Stmt) {
        match statement {
            ast::Stmt::FunctionDef(function) => {
                self.local_import_declarations(function.start().into(), &function.body);
                self.declaration(function, "def", function.name.as_str());
                self.function_arguments(&function.args);
                if let Some(annotation) = &function.returns {
                    self.annotation(annotation);
                }
                for decorator in &function.decorator_list {
                    self.expression(decorator);
                }
                self.nested(&function.body);
            }
            ast::Stmt::AsyncFunctionDef(function) => {
                self.local_import_declarations(function.start().into(), &function.body);
                self.declaration(function, "def", function.name.as_str());
                self.function_arguments(&function.args);
                if let Some(annotation) = &function.returns {
                    self.annotation(annotation);
                }
                for decorator in &function.decorator_list {
                    self.expression(decorator);
                }
                self.nested(&function.body);
            }
            ast::Stmt::ClassDef(class) => {
                self.declaration(class, "class", class.name.as_str());
                let base_epochs = class
                    .bases
                    .iter()
                    .filter_map(|base| {
                        attribute_path(base)
                            .and_then(|(name, _)| self.alias_epoch(&name, base.start().into()))
                    })
                    .collect::<Vec<_>>();
                for base in &class.bases {
                    self.annotation(base);
                }
                for keyword in &class.keywords {
                    self.expression(&keyword.value);
                }
                for decorator in &class.decorator_list {
                    self.expression(decorator);
                }
                self.nested(&class.body);
                if !base_epochs.is_empty() {
                    let start: u32 = class.start().into();
                    let source = &self.loader.modules[self.id].source;
                    let line_start = source[..start as usize]
                        .rfind('\n')
                        .map(|index| index + 1)
                        .unwrap_or(0);
                    let indent = &source[line_start..start as usize];
                    let checks = base_epochs
                        .iter()
                        .map(|epoch| format!("_pyrust_alias_epoch_guard({epoch})"))
                        .collect::<Vec<_>>()
                        .join("; ");
                    self.replace(start, start, format!("{checks}\n{indent}"));
                }
            }
            ast::Stmt::AnnAssign(assignment) => {
                self.expression(&assignment.target);
                self.annotation(&assignment.annotation);
                if let Some(value) = &assignment.value {
                    self.expression(value);
                }
            }
            ast::Stmt::Assign(assignment) => {
                for target in &assignment.targets {
                    self.expression(target);
                }
                self.expression(&assignment.value);
            }
            ast::Stmt::AugAssign(assignment) => {
                self.expression(&assignment.target);
                self.expression(&assignment.value);
            }
            ast::Stmt::Return(returned) => {
                if let Some(value) = &returned.value {
                    self.expression(value);
                }
            }
            ast::Stmt::Expr(expression) => self.expression(&expression.value),
            ast::Stmt::If(conditional) => {
                self.expression(&conditional.test);
                self.nested(&conditional.body);
                self.nested(&conditional.orelse);
            }
            ast::Stmt::While(repeated) => {
                self.expression(&repeated.test);
                self.nested(&repeated.body);
                self.nested(&repeated.orelse);
            }
            ast::Stmt::For(repeated) => {
                self.expression(&repeated.target);
                self.expression(&repeated.iter);
                self.nested(&repeated.body);
                self.nested(&repeated.orelse);
            }
            ast::Stmt::AsyncFor(repeated) => {
                self.expression(&repeated.target);
                self.expression(&repeated.iter);
                self.nested(&repeated.body);
                self.nested(&repeated.orelse);
            }
            ast::Stmt::With(with) => {
                for item in &with.items {
                    self.expression(&item.context_expr);
                    if let Some(target) = &item.optional_vars {
                        self.expression(target);
                    }
                }
                self.nested(&with.body);
            }
            ast::Stmt::AsyncWith(with) => {
                for item in &with.items {
                    self.expression(&item.context_expr);
                    if let Some(target) = &item.optional_vars {
                        self.expression(target);
                    }
                }
                self.nested(&with.body);
            }
            ast::Stmt::Raise(raise) => {
                if let Some(value) = &raise.exc {
                    self.expression(value);
                }
                if let Some(value) = &raise.cause {
                    self.expression(value);
                }
            }
            ast::Stmt::Try(attempt) => {
                self.nested(&attempt.body);
                self.nested(&attempt.orelse);
                self.nested(&attempt.finalbody);
                for handler in &attempt.handlers {
                    let ast::ExceptHandler::ExceptHandler(handler) = handler;
                    if let Some(name) = &handler.name {
                        self.declaration(handler, "as", name.as_str());
                    }
                    if let Some(ty) = &handler.type_ {
                        self.expression(ty);
                    }
                    self.nested(&handler.body);
                }
            }
            ast::Stmt::Assert(assertion) => {
                self.expression(&assertion.test);
                if let Some(message) = &assertion.msg {
                    self.expression(message);
                }
            }
            ast::Stmt::Delete(deletion) => {
                for target in &deletion.targets {
                    self.expression(target);
                }
            }
            ast::Stmt::Global(declaration) => {
                let start = u32::from(declaration.start());
                let end = u32::from(declaration.end());
                let text =
                    self.loader.modules[self.id].source[start as usize..end as usize].to_owned();
                for (token, range) in
                    rustpython_parser::lexer::lex(&text, rustpython_parser::Mode::Module)
                        .filter_map(Result::ok)
                {
                    if let rustpython_parser::Tok::Name { name } = token {
                        if let Some(binding) = self.loader.modules[self.id].bindings.get(&name) {
                            if let Ok(rewritten) = self.loader.resolve_binding(binding, &[]) {
                                self.replace(
                                    start + u32::from(range.start()),
                                    start + u32::from(range.end()),
                                    rewritten,
                                );
                            }
                        }
                    }
                }
            }

            _ => {}
        }
    }

    fn alias_epoch(&self, name: &str, offset: u32) -> Option<String> {
        if !self.loader.runtime_modules {
            return None;
        }
        let aliases = &self.loader.modules[self.id].guarded_aliases;
        aliases
            .iter()
            .filter(|alias| {
                alias.name == name
                    && alias
                        .scope
                        .is_some_and(|(start, end)| start <= offset && offset < end)
            })
            .min_by_key(|alias| alias.scope.map(|(start, end)| end - start).unwrap())
            .or_else(|| {
                aliases
                    .iter()
                    .find(|alias| alias.name == name && alias.scope.is_none())
            })
            .map(|alias| mangled(self.id, &alias.epoch))
    }
    fn rewritten_expression(&self, expression: &ast::Expr) -> String {
        let start: u32 = expression.start().into();
        let end: u32 = expression.end().into();
        let mut cursor = start;
        let mut result = String::new();
        for replacement in self
            .replacements
            .values()
            .filter(|replacement| replacement.start >= start && replacement.end <= end)
        {
            if replacement.start < cursor {
                continue;
            }
            result.push_str(
                &self.loader.modules[self.id].source[cursor as usize..replacement.start as usize],
            );
            result.push_str(&replacement.text);
            cursor = replacement.end;
        }
        result.push_str(&self.loader.modules[self.id].source[cursor as usize..end as usize]);
        result
    }
    fn expression(&mut self, expression: &ast::Expr) {
        let offset: u32 = expression.start().into();
        if self.annotation_depth == 0 {
            if let ast::Expr::Call(call) = expression {
                let callee = if let ast::Expr::Subscript(subscript) = &*call.func {
                    &*subscript.value
                } else {
                    &*call.func
                };
                if let Some((name, _)) = attribute_path(callee) {
                    if let Some(epoch) = self.alias_epoch(&name, offset) {
                        if self.guarded_calls.insert(offset) {
                            self.expression(expression);
                            let inner = self.rewritten_expression(expression);
                            self.replace(
                                offset,
                                expression.end().into(),
                                format!("(_pyrust_alias_epoch_guard({epoch}), {inner})[1]"),
                            );
                            return;
                        }
                    }
                }
            }
        }
        if matches!(expression, ast::Expr::Name(name) if name.ctx == ast::ExprContext::Store)
            && self.class_context(expression.start().into())
        {
            return;
        }
        if self.annotation_depth > 0 {
            if let ast::Expr::Constant(value) = expression {
                if let ast::Constant::Str(value) = &value.value {
                    if let Some(rewritten) =
                        self.quoted_annotation(value, expression.start().into())
                    {
                        self.replace(
                            expression.start().into(),
                            expression.end().into(),
                            format!("{rewritten:?}"),
                        );
                        return;
                    }
                }
            }
        }
        if let Some((name, attributes)) = attribute_path(expression) {
            let offset = expression.start().into();
            if !self.shadowed(&name, offset) {
                if name == "__name__" && attributes.is_empty() {
                    let value = if self.entry {
                        "__main__"
                    } else {
                        &self.loader.modules[self.id].name
                    };
                    self.replace(offset, expression.end().into(), format!("{value:?}"));
                    return;
                }
                if let Some(binding) = self.binding(&name, offset) {
                    if self.annotation_depth == 0
                        && !attributes.is_empty()
                        && matches!(binding, Binding::Module { .. })
                        && matches!(expression,ast::Expr::Attribute(attribute) if attribute.ctx==ast::ExprContext::Load)
                    {
                        if let Some((module, symbol, remaining)) =
                            self.loader.module_value_binding(&binding, &attributes)
                        {
                            let source = mangled(module, &symbol);
                            let suffix = remaining
                                .iter()
                                .map(|attribute| format!(".{attribute}"))
                                .collect::<String>();
                            let replacement = format!(
                                "_pyrust_module_get({source:?}, {:?}, {symbol:?}){suffix}",
                                self.loader.modules[module].name
                            );
                            let replacement = if !self.guarded_calls.contains(&offset) {
                                if let Some(epoch) = self.alias_epoch(&name, offset) {
                                    format!(
                                        "(_pyrust_alias_epoch_guard({epoch}), {replacement})[1]"
                                    )
                                } else {
                                    replacement
                                }
                            } else {
                                replacement
                            };
                            self.replace(offset, expression.end().into(), replacement);
                            return;
                        }
                    }
                    match self.loader.resolve_binding(&binding, &attributes) {
                        Ok(replacement) => {
                            let replacement = if self.annotation_depth == 0
                                && (matches!(expression,ast::Expr::Name(name) if name.ctx==ast::ExprContext::Load)
                                    || matches!(expression,ast::Expr::Attribute(attribute) if attribute.ctx==ast::ExprContext::Load))
                                && !self.guarded_calls.contains(&offset)
                            {
                                if let Some(epoch) = self.alias_epoch(&name, offset) {
                                    format!(
                                        "(_pyrust_alias_epoch_guard({epoch}), {replacement})[1]"
                                    )
                                } else {
                                    replacement
                                }
                            } else {
                                replacement
                            };
                            self.replace(offset, expression.end().into(), replacement);
                            return;
                        }
                        Err(message) => {
                            self.loader.error(self.id, offset, message);
                            return;
                        }
                    }
                }
            }
        }
        match expression {
            ast::Expr::BoolOp(operation) => {
                for item in &operation.values {
                    self.expression(item);
                }
            }
            ast::Expr::NamedExpr(assignment) => {
                self.expression(&assignment.target);
                self.expression(&assignment.value);
            }
            ast::Expr::BinOp(operation) => {
                self.expression(&operation.left);
                self.expression(&operation.right);
            }
            ast::Expr::UnaryOp(operation) => self.expression(&operation.operand),
            ast::Expr::Lambda(lambda) => {
                self.function_arguments(&lambda.args);
                let locals = lambda
                    .args
                    .posonlyargs
                    .iter()
                    .chain(&lambda.args.args)
                    .map(|argument| argument.def.arg.to_string())
                    .collect();
                self.regions.push(ScopeRegion {
                    start: lambda.body.start().into(),
                    end: lambda.body.end().into(),
                    locals,
                    class: false,
                    bound_at: BTreeMap::new(),
                });
                self.expression(&lambda.body);
                self.regions.pop();
            }
            ast::Expr::IfExp(conditional) => {
                self.expression(&conditional.test);
                self.expression(&conditional.body);
                self.expression(&conditional.orelse);
            }
            ast::Expr::Dict(dictionary) => {
                for key in dictionary.keys.iter().flatten() {
                    self.expression(key);
                }
                for value in &dictionary.values {
                    self.expression(value);
                }
            }
            ast::Expr::Set(set) => {
                for value in &set.elts {
                    self.expression(value);
                }
            }
            ast::Expr::List(list) => {
                for value in &list.elts {
                    self.expression(value);
                }
            }
            ast::Expr::Tuple(tuple) => {
                for value in &tuple.elts {
                    self.expression(value);
                }
            }
            ast::Expr::ListComp(comprehension) => {
                self.comprehensions(&comprehension.generators);
                self.expression(&comprehension.elt);
            }
            ast::Expr::SetComp(comprehension) => {
                self.comprehensions(&comprehension.generators);
                self.expression(&comprehension.elt);
            }
            ast::Expr::DictComp(comprehension) => {
                self.comprehensions(&comprehension.generators);
                self.expression(&comprehension.key);
                self.expression(&comprehension.value);
            }
            ast::Expr::GeneratorExp(comprehension) => {
                self.comprehensions(&comprehension.generators);
                self.expression(&comprehension.elt);
            }
            ast::Expr::Await(awaited) => self.expression(&awaited.value),
            ast::Expr::Yield(yielded) => {
                if let Some(value) = &yielded.value {
                    self.expression(value);
                }
            }
            ast::Expr::YieldFrom(yielded) => self.expression(&yielded.value),
            ast::Expr::Compare(comparison) => {
                self.expression(&comparison.left);
                for value in &comparison.comparators {
                    self.expression(value);
                }
            }
            ast::Expr::Call(call) => {
                self.expression(&call.func);
                for argument in &call.args {
                    self.expression(argument);
                }
                for keyword in &call.keywords {
                    self.expression(&keyword.value);
                }
            }
            ast::Expr::FormattedValue(formatted) => {
                self.expression(&formatted.value);
                if let Some(specification) = &formatted.format_spec {
                    self.expression(specification);
                }
            }
            ast::Expr::JoinedStr(joined) => {
                for item in &joined.values {
                    self.expression(item);
                }
            }
            ast::Expr::Attribute(attribute) => self.expression(&attribute.value),
            ast::Expr::Subscript(subscript) => {
                self.expression(&subscript.value);
                self.expression(&subscript.slice);
            }
            ast::Expr::Starred(starred) => self.expression(&starred.value),
            ast::Expr::Slice(slice) => {
                for bound in [&slice.lower, &slice.upper, &slice.step]
                    .into_iter()
                    .flatten()
                {
                    self.expression(bound);
                }
            }
            _ => {}
        }
    }

    fn comprehensions(&mut self, generators: &[ast::Comprehension]) {
        for generator in generators {
            self.expression(&generator.target);
            self.expression(&generator.iter);
            for condition in &generator.ifs {
                self.expression(condition);
            }
        }
    }
}

fn same_binding(left: &Binding, right: &Binding) -> bool {
    match (left, right) {
        (
            Binding::Symbol {
                module: left,
                name: a,
            },
            Binding::Symbol {
                module: right,
                name: b,
            },
        ) => left == right && a == b,
        (Binding::Module { name: left }, Binding::Module { name: right }) => left == right,
        (Binding::NativeSymbol { name: left }, Binding::NativeSymbol { name: right })
        | (Binding::NativeModule { name: left }, Binding::NativeModule { name: right }) => {
            left == right
        }
        _ => false,
    }
}

fn native_binding(module: &str, name: &str) -> Option<Binding> {
    let symbol = match (module, name) {
        (
            "asyncio",
            "run" | "create_task" | "sleep" | "yield_now" | "gather" | "Task" | "Coroutine",
        ) => {
            format!("_pyrust_asyncio_{name}")
        }
        ("asyncio", "CancelledError") => "CancelledError".to_owned(),
        ("pyrustc", "concurrent") => {
            return Some(Binding::NativeModule {
                name: "pyrustc.concurrent".to_owned(),
            });
        }
        ("pyrustc.concurrent", "spawn" | "Thread" | "Queue") => {
            format!("_pyrust_concurrent_{name}")
        }
        ("types", "TracebackType") => "_pyrust_types_TracebackType".to_owned(),
        _ => return None,
    };
    Some(Binding::NativeSymbol { name: symbol })
}

fn typing_import(import: &ast::StmtImportFrom) -> bool {
    import.level.map(|level| level.to_u32()).unwrap_or(0) == 0
        && import
            .module
            .as_ref()
            .is_some_and(|name| matches!(name.as_str(), "typing" | "collections.abc"))
}

fn module_name(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let mut parts = relative
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    if let Some(last) = parts.last_mut() {
        if last == "__init__.py" {
            parts.pop();
        } else if last.ends_with(".py") {
            last.truncate(last.len() - 3);
        }
    }
    parts.join(".")
}

fn mangled(module: usize, name: &str) -> String {
    format!("_pyrust_module_{module}_{name}")
}

fn attribute_path(expression: &ast::Expr) -> Option<(String, Vec<String>)> {
    match expression {
        ast::Expr::Name(name) => Some((name.id.to_string(), Vec::new())),
        ast::Expr::Attribute(attribute) => {
            let (name, mut path) = attribute_path(&attribute.value)?;
            path.push(attribute.attr.to_string());
            Some((name, path))
        }
        _ => None,
    }
}

fn target_names(target: &ast::Expr, names: &mut BTreeSet<String>) {
    match target {
        ast::Expr::Name(name) => {
            names.insert(name.id.to_string());
        }
        ast::Expr::Tuple(tuple) => {
            for item in &tuple.elts {
                target_names(item, names);
            }
        }
        ast::Expr::List(list) => {
            for item in &list.elts {
                target_names(item, names);
            }
        }
        _ => {}
    }
}

fn declared_names(statements: &[ast::Stmt], names: &mut BTreeSet<String>) {
    for statement in statements {
        match statement {
            ast::Stmt::FunctionDef(function) => {
                names.insert(function.name.to_string());
            }
            ast::Stmt::AsyncFunctionDef(function) => {
                names.insert(function.name.to_string());
            }
            ast::Stmt::ClassDef(class) => {
                names.insert(class.name.to_string());
            }
            ast::Stmt::AnnAssign(assignment) => target_names(&assignment.target, names),
            ast::Stmt::Assign(assignment) => {
                for target in &assignment.targets {
                    target_names(target, names);
                }
            }
            ast::Stmt::AugAssign(assignment) => target_names(&assignment.target, names),
            ast::Stmt::For(repeated) => {
                target_names(&repeated.target, names);
                declared_names(&repeated.body, names);
                declared_names(&repeated.orelse, names);
            }
            ast::Stmt::AsyncFor(repeated) => {
                target_names(&repeated.target, names);
                declared_names(&repeated.body, names);
                declared_names(&repeated.orelse, names);
            }
            ast::Stmt::While(repeated) => {
                declared_names(&repeated.body, names);
                declared_names(&repeated.orelse, names);
            }
            ast::Stmt::If(conditional) => {
                declared_names(&conditional.body, names);
                declared_names(&conditional.orelse, names);
            }
            ast::Stmt::Try(attempt) => {
                declared_names(&attempt.body, names);
                declared_names(&attempt.orelse, names);
                declared_names(&attempt.finalbody, names);
                for handler in &attempt.handlers {
                    let ast::ExceptHandler::ExceptHandler(handler) = handler;
                    if let Some(name) = &handler.name {
                        names.insert(name.to_string());
                    }
                    declared_names(&handler.body, names);
                }
            }
            ast::Stmt::With(with) => {
                for item in &with.items {
                    if let Some(target) = &item.optional_vars {
                        target_names(target, names);
                    }
                }
                declared_names(&with.body, names);
            }
            ast::Stmt::AsyncWith(with) => {
                for item in &with.items {
                    if let Some(target) = &item.optional_vars {
                        target_names(target, names);
                    }
                }
                declared_names(&with.body, names);
            }
            _ => {}
        }
    }
}

fn scope_regions(statements: &[ast::Stmt], regions: &mut Vec<ScopeRegion>) {
    for statement in statements {
        match statement {
            ast::Stmt::FunctionDef(function) => {
                function_region(
                    &function.args,
                    &function.body,
                    function.end().into(),
                    regions,
                );
            }
            ast::Stmt::AsyncFunctionDef(function) => {
                function_region(
                    &function.args,
                    &function.body,
                    function.end().into(),
                    regions,
                );
            }
            ast::Stmt::ClassDef(class) => {
                let mut locals = BTreeSet::new();
                declared_names(&class.body, &mut locals);
                if let Some(first) = class.body.first() {
                    regions.push(ScopeRegion {
                        start: first.start().into(),
                        end: class.end().into(),
                        locals,
                        class: true,
                        bound_at: class_bindings(&class.body),
                    });
                }
                scope_regions(&class.body, regions);
            }
            ast::Stmt::If(conditional) => {
                scope_regions(&conditional.body, regions);
                scope_regions(&conditional.orelse, regions);
            }
            ast::Stmt::For(repeated) => {
                scope_regions(&repeated.body, regions);
                scope_regions(&repeated.orelse, regions);
            }
            ast::Stmt::AsyncFor(repeated) => {
                scope_regions(&repeated.body, regions);
                scope_regions(&repeated.orelse, regions);
            }
            ast::Stmt::While(repeated) => {
                scope_regions(&repeated.body, regions);
                scope_regions(&repeated.orelse, regions);
            }
            ast::Stmt::Try(attempt) => {
                scope_regions(&attempt.body, regions);
                scope_regions(&attempt.orelse, regions);
                scope_regions(&attempt.finalbody, regions);
                for handler in &attempt.handlers {
                    let ast::ExceptHandler::ExceptHandler(handler) = handler;
                    scope_regions(&handler.body, regions);
                }
            }
            ast::Stmt::With(with) => scope_regions(&with.body, regions),
            ast::Stmt::AsyncWith(with) => scope_regions(&with.body, regions),
            _ => {}
        }
    }
}

fn function_region(
    arguments: &ast::Arguments,
    body: &[ast::Stmt],
    end: u32,
    regions: &mut Vec<ScopeRegion>,
) {
    let mut locals = BTreeSet::new();
    declared_names(body, &mut locals);
    let mut global_names = BTreeSet::new();
    global_bindings(body, &mut global_names);
    locals.retain(|name| !global_names.contains(name));
    for argument in arguments
        .posonlyargs
        .iter()
        .chain(&arguments.args)
        .chain(&arguments.kwonlyargs)
    {
        locals.insert(argument.def.arg.to_string());
    }
    for argument in [&arguments.vararg, &arguments.kwarg].into_iter().flatten() {
        locals.insert(argument.arg.to_string());
    }
    if let Some(first) = body.first() {
        regions.push(ScopeRegion {
            start: first.start().into(),
            end,
            locals,
            class: false,
            bound_at: BTreeMap::new(),
        });
    }
    scope_regions(body, regions);
}

fn class_bindings(statements: &[ast::Stmt]) -> BTreeMap<String, u32> {
    let mut result = BTreeMap::new();
    for statement in statements {
        let mut names = BTreeSet::new();
        let end = match statement {
            ast::Stmt::AnnAssign(assignment) if assignment.value.is_some() => {
                target_names(&assignment.target, &mut names);
                assignment.value.as_ref().unwrap().end().into()
            }
            ast::Stmt::Assign(assignment) => {
                for target in &assignment.targets {
                    target_names(target, &mut names);
                }
                assignment.value.end().into()
            }
            ast::Stmt::FunctionDef(function) => {
                names.insert(function.name.to_string());
                function.end().into()
            }
            ast::Stmt::AsyncFunctionDef(function) => {
                names.insert(function.name.to_string());
                function.end().into()
            }
            ast::Stmt::ClassDef(class) => {
                names.insert(class.name.to_string());
                class.end().into()
            }
            _ => continue,
        };
        for name in names {
            result.entry(name).or_insert(end);
        }
    }
    result
}

fn global_bindings(statements: &[ast::Stmt], names: &mut BTreeSet<String>) {
    for statement in statements {
        match statement {
            ast::Stmt::Global(declaration) => {
                names.extend(declaration.names.iter().map(ToString::to_string))
            }
            ast::Stmt::If(conditional) => {
                global_bindings(&conditional.body, names);
                global_bindings(&conditional.orelse, names);
            }
            ast::Stmt::For(repeated) => {
                global_bindings(&repeated.body, names);
                global_bindings(&repeated.orelse, names);
            }
            ast::Stmt::AsyncFor(repeated) => {
                global_bindings(&repeated.body, names);
                global_bindings(&repeated.orelse, names);
            }
            ast::Stmt::While(repeated) => {
                global_bindings(&repeated.body, names);
                global_bindings(&repeated.orelse, names);
            }
            ast::Stmt::Try(attempt) => {
                global_bindings(&attempt.body, names);
                global_bindings(&attempt.orelse, names);
                global_bindings(&attempt.finalbody, names);
                for handler in &attempt.handlers {
                    let ast::ExceptHandler::ExceptHandler(handler) = handler;
                    global_bindings(&handler.body, names);
                }
            }
            ast::Stmt::With(with) => global_bindings(&with.body, names),
            ast::Stmt::AsyncWith(with) => global_bindings(&with.body, names),
            _ => {}
        }
    }
}

fn line_column(source: &str, offset: u32) -> (usize, usize) {
    let mut offset = (offset as usize).min(source.len());
    while !source.is_char_boundary(offset) {
        offset -= 1;
    }
    let prefix = &source[..offset];
    (
        prefix.bytes().filter(|byte| *byte == b'\n').count() + 1,
        prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1,
    )
}

fn source_diagnostic(path: &Path, source: &str, offset: u32, message: String) -> Diagnostic {
    let (line, column) = line_column(source, offset);
    Diagnostic {
        filename: path.to_string_lossy().into_owned(),
        offset,
        line,
        column,
        message,
    }
}

fn path_diagnostic(path: &Path, message: String) -> Diagnostic {
    source_diagnostic(path, "", 0, message)
}

/// Declarations execute in their original control-flow positions; this walk only hoists static metadata.
pub(crate) fn module_declarations(body: &[ast::Stmt], out: &mut Vec<ast::Stmt>) {
    for statement in body {
        match statement {
            ast::Stmt::If(n) => {
                module_declarations(&n.body, out);
                module_declarations(&n.orelse, out);
            }
            ast::Stmt::While(n) => {
                module_declarations(&n.body, out);
                module_declarations(&n.orelse, out);
            }
            ast::Stmt::For(n) => {
                module_declarations(&n.body, out);
                module_declarations(&n.orelse, out);
            }
            ast::Stmt::With(n) => module_declarations(&n.body, out),
            ast::Stmt::AsyncWith(n) => module_declarations(&n.body, out),
            ast::Stmt::Try(n) => {
                module_declarations(&n.body, out);
                module_declarations(&n.orelse, out);
                module_declarations(&n.finalbody, out);
                for h in &n.handlers {
                    let ast::ExceptHandler::ExceptHandler(h) = h;
                    module_declarations(&h.body, out);
                }
            }
            _ => out.push(statement.clone()),
        }
    }
}
fn collect_import_sites(
    body: &[ast::Stmt],
    scope: Option<(u32, u32)>,
    out: &mut Vec<(ast::Stmt, Option<(u32, u32)>, bool)>,
) {
    fn walk(
        body: &[ast::Stmt],
        scope: Option<(u32, u32)>,
        nested: bool,
        out: &mut Vec<(ast::Stmt, Option<(u32, u32)>, bool)>,
    ) {
        for statement in body {
            match statement {
                ast::Stmt::Import(_) | ast::Stmt::ImportFrom(_) => {
                    out.push((statement.clone(), scope, nested))
                }
                ast::Stmt::FunctionDef(n) => {
                    walk(&n.body, Some((n.start().into(), n.end().into())), true, out)
                }
                ast::Stmt::AsyncFunctionDef(n) => {
                    walk(&n.body, Some((n.start().into(), n.end().into())), true, out)
                }
                ast::Stmt::ClassDef(n) => walk(&n.body, scope, true, out),
                ast::Stmt::If(n) => {
                    walk(&n.body, scope, true, out);
                    walk(&n.orelse, scope, true, out);
                }
                ast::Stmt::While(n) => {
                    walk(&n.body, scope, true, out);
                    walk(&n.orelse, scope, true, out);
                }
                ast::Stmt::For(n) => {
                    walk(&n.body, scope, true, out);
                    walk(&n.orelse, scope, true, out);
                }
                ast::Stmt::With(n) => walk(&n.body, scope, true, out),
                ast::Stmt::AsyncWith(n) => walk(&n.body, scope, true, out),
                ast::Stmt::Try(n) => {
                    walk(&n.body, scope, true, out);
                    walk(&n.orelse, scope, true, out);
                    walk(&n.finalbody, scope, true, out);
                    for h in &n.handlers {
                        let ast::ExceptHandler::ExceptHandler(h) = h;
                        walk(&h.body, scope, true, out);
                    }
                }
                _ => {}
            }
        }
    }
    walk(body, scope, false, out)
}
