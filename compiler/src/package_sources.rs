//! Explicit build-time Python source roots. No sys.path/PYTHONPATH discovery and
//! no loading of Python extension modules happen in this resolver.
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fmt, fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Module,
    Package,
    Namespace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamespacePortion {
    pub path: PathBuf,
    pub root: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleSource {
    /// The full canonical import name, independent of a user's local alias.
    pub name: String,
    pub path: PathBuf,
    pub root: PathBuf,
    pub kind: SourceKind,
    pub namespace_portions: Vec<NamespacePortion>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveError {
    Missing {
        name: String,
    },
    StubOnly {
        name: String,
        path: PathBuf,
        root: PathBuf,
    },
    OutsideRoot {
        name: String,
        path: PathBuf,
        root: PathBuf,
    },
    InvalidName {
        name: String,
    },
    Io {
        path: PathBuf,
        message: String,
    },
}
impl fmt::Display for ResolveError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { name } => write!(
                output,
                "module {name:?} is absent from explicit source roots"
            ),
            Self::StubOnly { name, path, .. } => write!(
                output,
                "module {name:?} has a .pyi interface but no .py implementation: {}",
                path.display()
            ),
            Self::OutsideRoot { name, path, root } => write!(
                output,
                "module {name:?} resolves outside source root {}: {}",
                root.display(),
                path.display()
            ),
            Self::InvalidName { name } => write!(output, "invalid canonical module name {name:?}"),
            Self::Io { path, message } => {
                write!(output, "cannot inspect {}: {message}", path.display())
            }
        }
    }
}
impl std::error::Error for ResolveError {}

/// Keep genuine absence separate from an invalid source or a pending native
/// adapter. Optional native modules may fill only the former.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InventoryResolveError {
    Source(ResolveError),
    Inventory(String),
}
impl fmt::Display for InventoryResolveError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(error) => error.fmt(output),
            Self::Inventory(error) => output.write_str(error),
        }
    }
}
impl std::error::Error for InventoryResolveError {}
impl From<ResolveError> for InventoryResolveError {
    fn from(error: ResolveError) -> Self {
        Self::Source(error)
    }
}

fn io(path: &Path, error: std::io::Error) -> ResolveError {
    ResolveError::Io {
        path: path.into(),
        message: error.to_string(),
    }
}

pub(crate) fn valid_name(name: &str) -> bool {
    // Source import syntax is validated by the Python parser. Dynamically
    // included names can start with digits (for example Django migrations).
    // Here names must be structural dotted components, never paths. Preserve non-ASCII
    // scalars (including combining marks), without normalizing module identity.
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

fn entries(path: &Path) -> Result<BTreeMap<OsString, PathBuf>, ResolveError> {
    // Explicit spelling also preserves import case on case-insensitive hosts.
    fs::read_dir(path)
        .map_err(|error| io(path, error))?
        .map(|entry| {
            entry
                .map(|entry| (entry.file_name(), entry.path()))
                .map_err(|error| io(path, error))
        })
        .collect()
}

fn checked(path: &Path, root: &Path, name: &str) -> Result<PathBuf, ResolveError> {
    let canonical = fs::canonicalize(path).map_err(|error| io(path, error))?;
    if !canonical.starts_with(root) {
        return Err(ResolveError::OutsideRoot {
            name: name.into(),
            path: canonical,
            root: root.into(),
        });
    }
    Ok(canonical)
}

#[derive(Clone, Debug)]
pub struct SourceResolver {
    roots: Vec<PathBuf>,
}
impl SourceResolver {
    pub fn new(roots: impl IntoIterator<Item = PathBuf>) -> Result<Self, ResolveError> {
        let mut canonical_roots = Vec::new();
        for root in roots {
            let canonical = fs::canonicalize(&root).map_err(|error| io(&root, error))?;
            if !canonical.is_dir() {
                return Err(ResolveError::Io {
                    path: canonical,
                    message: "source root is not a directory".into(),
                });
            }
            if !canonical_roots.contains(&canonical) {
                canonical_roots.push(canonical);
            }
        }
        Ok(Self {
            roots: canonical_roots,
        })
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    pub fn resolve(&self, name: &str) -> Result<ModuleSource, ResolveError> {
        if !valid_name(name) {
            return Err(ResolveError::InvalidName { name: name.into() });
        }
        let components = name.split('.').collect::<Vec<_>>();
        let mut locations = self
            .roots
            .iter()
            .map(|root| NamespacePortion {
                path: root.clone(),
                root: root.clone(),
            })
            .collect::<Vec<_>>();
        for (index, component) in components.iter().enumerate() {
            let last = index + 1 == components.len();
            let mut namespaces = Vec::new();
            let mut stub = None;
            let mut provider = None;
            for location in &locations {
                let directory_entries = entries(&location.path)?;
                if let Some(candidate) = directory_entries.get(&OsString::from(component)) {
                    let directory = checked(candidate, &location.root, name)?;
                    if directory.is_dir() {
                        let package_entries = entries(&directory)?;
                        if let Some(initializer) =
                            package_entries.get(&OsString::from("__init__.py"))
                        {
                            let initializer = checked(initializer, &location.root, name)?;
                            if initializer.is_file() {
                                provider = Some((
                                    initializer,
                                    location.root.clone(),
                                    SourceKind::Package,
                                    directory,
                                ));
                                break;
                            }
                        }
                        // __init__.pyi is not executable. Its directory remains
                        // a namespace portion, just as on CPython.
                        namespaces.push(NamespacePortion {
                            path: directory,
                            root: location.root.clone(),
                        });
                    }
                }
                if let Some(candidate) =
                    directory_entries.get(&OsString::from(format!("{component}.py")))
                {
                    let module = checked(candidate, &location.root, name)?;
                    if module.is_file() {
                        provider = Some((
                            module,
                            location.root.clone(),
                            SourceKind::Module,
                            location.path.clone(),
                        ));
                        break;
                    }
                }
                if stub.is_none() {
                    if let Some(candidate) =
                        directory_entries.get(&OsString::from(format!("{component}.pyi")))
                    {
                        let path = checked(candidate, &location.root, name)?;
                        if path.is_file() {
                            stub = Some((path, location.root.clone()));
                        }
                    }
                }
            }
            if let Some((path, root, kind, parent)) = provider {
                if last {
                    return Ok(ModuleSource {
                        name: name.into(),
                        path,
                        root,
                        kind,
                        namespace_portions: Vec::new(),
                    });
                }
                if kind == SourceKind::Module {
                    return Err(ResolveError::Missing { name: name.into() });
                }
                locations = vec![NamespacePortion { path: parent, root }];
            } else if !namespaces.is_empty() {
                if last {
                    return Ok(ModuleSource {
                        name: name.into(),
                        path: namespaces[0].path.clone(),
                        root: namespaces[0].root.clone(),
                        kind: SourceKind::Namespace,
                        namespace_portions: namespaces,
                    });
                }
                locations = namespaces;
            } else if let Some((path, root)) = stub {
                return Err(ResolveError::StubOnly {
                    name: name.into(),
                    path,
                    root,
                });
            } else {
                return Err(ResolveError::Missing { name: name.into() });
            }
        }
        unreachable!("a valid canonical name has at least one component")
    }
}

#[derive(Clone, Debug)]
pub struct SourceRoot {
    pub id: String,
    pub path: PathBuf,
}
#[derive(Clone, Debug)]
pub struct SourceFile {
    pub root_id: String,
    pub relative_path: PathBuf,
    pub sha256: String,
    pub kind: String,
    pub package: Option<String>,
}
#[derive(Clone, Debug)]
pub struct PackageRecord {
    pub name: String,
    pub version: String,
    pub source_tree_sha256: String,
    pub provenance: serde_json::Value,
}
#[derive(Clone, Debug)]
pub struct BinaryExtension {
    pub path: PathBuf,
    pub sha256: String,
    pub package: Option<String>,
    pub kind: String,
    pub module_name: Option<String>,
    pub root_id: Option<String>,
    pub relative_path: Option<PathBuf>,
}
#[derive(Clone, Debug)]
pub struct SourceInventory {
    pub roots: Vec<SourceRoot>,
    pub files: Vec<SourceFile>,
    pub packages: Vec<PackageRecord>,
    pub binary_extensions: Vec<BinaryExtension>,
    pub source_tree_sha256: String,
    resolver: SourceResolver,
}

fn field<'a>(value: &'a serde_json::Value, name: &str) -> Result<&'a str, String> {
    value
        .get(name)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("source inventory requires string {name}"))
}
fn array<'a>(
    value: &'a serde_json::Value,
    name: &str,
) -> Result<&'a Vec<serde_json::Value>, String> {
    value
        .get(name)
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| format!("source inventory requires array {name}"))
}
fn digest(value: &serde_json::Value, name: &str) -> Result<String, String> {
    let value = field(value, name)?;
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("invalid SHA256 in source inventory {name}"));
    }
    Ok(value.to_ascii_lowercase())
}
fn relative_file(path: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(path);
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(
            "inventory file paths must be nonempty relative paths without parent traversal".into(),
        );
    }
    Ok(path)
}

impl SourceInventory {
    pub fn load(path: &Path) -> Result<Self, String> {
        let body = fs::read_to_string(path).map_err(|error| error.to_string())?;
        let value: serde_json::Value =
            serde_json::from_str(&body).map_err(|error| error.to_string())?;
        if value
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
            != Some(1)
        {
            return Err("source inventory schema must be 1".into());
        }
        let base = path.parent().unwrap_or(Path::new("."));
        let mut roots = Vec::new();
        for item in array(&value, "roots")? {
            let id = field(item, "id")?.to_owned();
            if roots.iter().any(|root: &SourceRoot| root.id == id) {
                return Err(format!("duplicate source root id {id}"));
            }
            let path = fs::canonicalize(base.join(field(item, "path")?))
                .map_err(|error| error.to_string())?;
            if roots.iter().any(|root: &SourceRoot| root.path == path) {
                return Err("duplicate canonical source root".into());
            }
            roots.push(SourceRoot { id, path });
        }
        let resolver = SourceResolver::new(roots.iter().map(|root| root.path.clone()))
            .map_err(|error| error.to_string())?;
        let mut files = Vec::new();
        for item in array(&value, "files")? {
            let root_id = field(item, "root_id")?.to_owned();
            if !roots.iter().any(|root| root.id == root_id) {
                return Err(format!("file refers to unknown source root {root_id}"));
            }
            let relative_path = relative_file(field(item, "relative_path")?)?;
            if files.iter().any(|file: &SourceFile| {
                file.root_id == root_id && file.relative_path == relative_path
            }) {
                return Err("duplicate inventory file".into());
            }
            files.push(SourceFile {
                root_id,
                relative_path,
                sha256: digest(item, "sha256")?,
                kind: field(item, "kind")?.into(),
                package: item
                    .get("package")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
            });
        }
        let packages = array(&value, "packages")?
            .iter()
            .map(|item| {
                Ok(PackageRecord {
                    name: field(item, "name")?.into(),
                    version: field(item, "version")?.into(),
                    source_tree_sha256: digest(item, "source_tree_sha256")?,
                    provenance: item
                        .get("provenance")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut package_names = std::collections::BTreeSet::new();
        for package in &packages {
            if package.name.is_empty()
                || package.version.is_empty()
                || !package_names.insert(package.name.clone())
            {
                return Err("empty or duplicate source package identity".into());
            }
        }
        let binary_extensions = array(&value, "binary_extensions")?
            .iter()
            .map(|item| {
                Ok(BinaryExtension {
                    path: base.join(field(item, "path")?),
                    sha256: digest(item, "sha256")?,
                    package: item
                        .get("package")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                    kind: field(item, "kind")?.into(),
                    module_name: item
                        .get("module_name")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                    root_id: item
                        .get("root_id")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                    relative_path: item
                        .get("relative_path")
                        .and_then(serde_json::Value::as_str)
                        .map(relative_file)
                        .transpose()?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        for binary in &binary_extensions {
            if binary.root_id.is_some() != binary.relative_path.is_some() {
                return Err(
                    "binary inventory root_id and relative_path must occur together".into(),
                );
            }
            if binary
                .root_id
                .as_ref()
                .is_some_and(|id| !roots.iter().any(|root| &root.id == id))
            {
                return Err("binary inventory refers to an unknown source root".into());
            }
        }
        Ok(Self {
            roots,
            files,
            packages,
            binary_extensions,
            source_tree_sha256: digest(&value, "source_tree_sha256")?,
            resolver,
        })
    }

    pub fn resolver(&self) -> &SourceResolver {
        &self.resolver
    }

    pub fn verify_sources(&self) -> Result<(), String> {
        for file in &self.files {
            let root = self
                .roots
                .iter()
                .find(|root| root.id == file.root_id)
                .ok_or("inventory root disappeared")?;
            let path = checked(
                &root.path.join(&file.relative_path),
                &root.path,
                "<inventory>",
            )
            .map_err(|error| error.to_string())?;
            let actual = sha256_file(&path)?;
            if actual != file.sha256 {
                return Err(format!("source SHA256 mismatch: {}", path.display()));
            }
        }
        if inventory_tree_digest(self.files.iter()) != self.source_tree_sha256 {
            return Err("source tree SHA256 mismatch".into());
        }
        for package in &self.packages {
            if inventory_tree_digest(
                self.files
                    .iter()
                    .filter(|file| file.package.as_deref() == Some(package.name.as_str())),
            ) != package.source_tree_sha256
            {
                return Err(format!(
                    "package source tree SHA256 mismatch: {}",
                    package.name
                ));
            }
        }
        Ok(())
    }

    fn binary_locations(
        &self,
        binary: &BinaryExtension,
        roots: &[PathBuf],
    ) -> Result<Vec<(usize, PathBuf, bool)>, String> {
        let candidates =
            if let (Some(id), Some(relative)) = (&binary.root_id, &binary.relative_path) {
                let root = self
                    .roots
                    .iter()
                    .find(|root| &root.id == id)
                    .ok_or("binary source root disappeared")?;
                let index = roots
                    .iter()
                    .position(|path| path == &root.path)
                    .ok_or("binary source root is absent from search roots")?;
                vec![(index, root.path.join(relative))]
            } else {
                // Handwritten inventories can identify binaries by canonical path
                // under an explicit root. Captured snapshots use root_id because
                // binaries are inventoried at their original, uncopied locations.
                let path = fs::canonicalize(&binary.path).map_err(|error| {
                    format!(
                        "cannot associate binary {} with a source root: {error}",
                        binary.path.display()
                    )
                })?;
                let candidates = roots
                    .iter()
                    .enumerate()
                    .filter(|(_, root)| {
                        self.roots.iter().any(|item| &item.path == *root) && path.starts_with(root)
                    })
                    .map(|(index, _)| (index, path.clone()))
                    .collect::<Vec<_>>();
                if candidates.is_empty() {
                    return Err(format!(
                        "binary {} is outside every explicit source root",
                        path.display()
                    ));
                }
                candidates
            };
        candidates
            .into_iter()
            .map(|(index, path)| {
                let package = path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("__init__."));
                let parent = path.parent().ok_or("binary has no parent directory")?;
                let search_parent = if package {
                    parent
                        .parent()
                        .ok_or("binary package has no search parent")?
                } else {
                    parent
                };
                let search_parent = if search_parent.exists() {
                    checked(
                        search_parent,
                        &roots[index],
                        binary.module_name.as_deref().unwrap_or("<binary>"),
                    )
                    .map_err(|error| error.to_string())?
                } else {
                    search_parent.to_path_buf()
                };
                Ok((index, search_parent, package))
            })
            .collect()
    }

    /// Merge source and inventoried binary provider precedence without loading
    /// binaries. Inspect every parent component so an extension file cannot
    /// become a namespace package with unrelated source children.
    pub fn resolve_module(&self, name: &str) -> Result<ModuleSource, String> {
        self.resolve_module_in(name, &self.resolver)
            .map_err(|error| error.to_string())
    }

    /// Resolve project roots and inventoried providers as one ordered search.
    /// Preceding roots are used only for discovery: they gain no inventory hash
    /// record, and callers must still verify an external selected source before
    /// compiling it. No ambient Python search paths are consulted.
    pub fn resolve_with_preceding_roots(
        &self,
        name: &str,
        roots: impl IntoIterator<Item = PathBuf>,
    ) -> Result<ModuleSource, InventoryResolveError> {
        let resolver = SourceResolver::new(
            roots
                .into_iter()
                .chain(self.roots.iter().map(|root| root.path.clone())),
        )?;
        self.resolve_module_in(name, &resolver)
    }

    fn resolve_module_in(
        &self,
        name: &str,
        resolver: &SourceResolver,
    ) -> Result<ModuleSource, InventoryResolveError> {
        if !valid_name(name) {
            return Err(ResolveError::InvalidName { name: name.into() }.into());
        }
        let pending_binary = |prefix: &str, binary: &BinaryExtension| {
            format!(
                "module {prefix} requires a native binary adapter; inventory only, not loaded: {} (SHA256 {})",
                binary.path.display(),
                binary.sha256
            )
        };
        let components = name.split('.').collect::<Vec<_>>();
        let roots = resolver.roots();
        let mut locations = roots
            .iter()
            .map(|root| NamespacePortion {
                path: root.clone(),
                root: root.clone(),
            })
            .collect::<Vec<_>>();
        for index in 0..components.len() {
            let prefix = components[..=index].join(".");
            let source = resolver.resolve(&prefix);
            // Malformed names, root escapes and I/O failures never turn into
            // absence merely because another provider is available.
            if let Err(
                error @ (ResolveError::InvalidName { .. }
                | ResolveError::OutsideRoot { .. }
                | ResolveError::Io { .. }),
            ) = &source
            {
                return Err(error.clone().into());
            }
            let mut selected_binary = None;
            for binary in self
                .binary_extensions
                .iter()
                .filter(|binary| binary.module_name.as_deref() == Some(prefix.as_str()))
            {
                for (root_index, parent, package) in self
                    .binary_locations(binary, roots)
                    .map_err(InventoryResolveError::Inventory)?
                {
                    if !locations.iter().any(|location| {
                        location.root == roots[root_index] && location.path == parent
                    }) {
                        continue;
                    }
                    let rank = (root_index, if package { 0_u8 } else { 2_u8 });
                    if selected_binary
                        .as_ref()
                        .is_none_or(|(current, _)| rank < *current)
                    {
                        selected_binary = Some((rank, binary));
                    }
                }
            }
            let source_rank = source
                .as_ref()
                .ok()
                .filter(|source| source.kind != SourceKind::Namespace)
                .map(|source| {
                    let root_index = roots
                        .iter()
                        .position(|root| root == &source.root)
                        .expect("resolved source belongs to search roots");
                    (
                        root_index,
                        if source.kind == SourceKind::Package {
                            1_u8
                        } else {
                            3_u8
                        },
                    )
                });
            if let Some((rank, binary)) = selected_binary {
                if source_rank.is_none_or(|source_rank| rank < source_rank) {
                    return Err(InventoryResolveError::Inventory(pending_binary(
                        &prefix, binary,
                    )));
                }
            }
            let source = source?;
            if index + 1 == components.len() {
                return Ok(source);
            }
            locations = match source.kind {
                SourceKind::Package => vec![NamespacePortion {
                    path: source
                        .path
                        .parent()
                        .expect("package initializer has parent")
                        .to_path_buf(),
                    root: source.root,
                }],
                SourceKind::Namespace => source.namespace_portions,
                SourceKind::Module => {
                    return Err(ResolveError::Missing { name: name.into() }.into());
                }
            };
        }
        unreachable!("a valid module name has at least one component")
    }

    pub fn read_module(&self, name: &str) -> Result<(ModuleSource, String), String> {
        let source = self.resolve_module(name)?;
        if source.kind == SourceKind::Namespace {
            return Ok((source, String::new()));
        }
        let file = self
            .files
            .iter()
            .find(|file| {
                self.roots.iter().any(|root| {
                    root.id == file.root_id
                        && root.path == source.root
                        && root.path.join(&file.relative_path) == source.path
                })
            })
            .or_else(|| {
                self.files.iter().find(|file| {
                    self.roots.iter().any(|root| {
                        root.id == file.root_id
                            && root.path == source.root
                            && fs::canonicalize(root.path.join(&file.relative_path))
                                .ok()
                                .as_ref()
                                == Some(&source.path)
                    })
                })
            })
            .ok_or_else(|| {
                format!("resolved module {name} is absent from the pinned source inventory")
            })?;
        if file.kind != "python-source" {
            return Err(format!(
                "module {name} is not a Python implementation in the inventory"
            ));
        }
        // Hash and decode the same read. A source change between two separate
        // file reads must never substitute unchecked code after verification.
        let bytes = fs::read(&source.path).map_err(|error| error.to_string())?;
        if sha256(&bytes) != file.sha256 {
            return Err(format!("source SHA256 mismatch: {}", source.path.display()));
        }
        let body = String::from_utf8(bytes)
            .map_err(|error| format!("module {name} is not UTF-8 Python source: {error}"))?;
        Ok((source, body))
    }
}

fn inventory_tree_digest<'a>(files: impl Iterator<Item = &'a SourceFile>) -> String {
    let mut files = files
        .map(|file| {
            (
                &file.root_id,
                file.relative_path.to_string_lossy().replace('\\', "/"),
                &file.sha256,
            )
        })
        .collect::<Vec<_>>();
    files.sort_by(|left, right| (&left.0, &left.1).cmp(&(&right.0, &right.1)));
    let material = files
        .into_iter()
        .map(|(root_id, relative_path, digest)| {
            format!("{}/{}\0{}\n", root_id, relative_path, digest)
        })
        .collect::<String>();
    sha256(material.as_bytes())
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    sha256_file_size(path).map(|(digest, _)| digest)
}

pub(crate) fn sha256_file_size(path: &Path) -> Result<(String, u64), String> {
    (|| -> io::Result<_> {
        let mut file = fs::File::open(path)?;
        let mut digest = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        let mut total = 0u64;
        loop {
            let count = match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            total += count as u64;
            digest.update(&buffer[..count]);
        }
        Ok((format!("{:x}", digest.finalize()), total))
    })()
    .map_err(|error| format!("cannot hash {}: {error}", path.display()))
}

/// Artifact integrity hash shared with the Python source inventory collector.
pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "pyrustc-package-sources-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn root(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(&path).unwrap();
            path
        }
        fn file(&self, path: impl AsRef<Path>, body: &str) {
            let path = path.as_ref();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }
    }
    #[test]
    fn package_beats_module_and_later_regular_provider_beats_namespace() {
        let f = Fixture::new();
        let first = f.root("first");
        let second = f.root("second");
        f.file(first.join("choice.py"), "module");
        f.file(first.join("choice/__init__.py"), "package");
        f.file(first.join("shared/left.py"), "left");
        f.file(second.join("shared/__init__.py"), "regular");
        f.file(second.join("shared/right.py"), "right");
        let resolver = SourceResolver::new([first, second]).unwrap();
        assert_eq!(
            resolver.resolve("choice").unwrap().kind,
            SourceKind::Package
        );
        assert_eq!(
            resolver.resolve("shared.right").unwrap().name,
            "shared.right"
        );
        assert!(matches!(
            resolver.resolve("shared.left"),
            Err(ResolveError::Missing { .. })
        ));
    }
    #[test]
    fn namespace_portions_combine_and_stub_initializers_do_not_execute() {
        let f = Fixture::new();
        let first = f.root("first");
        let second = f.root("second");
        f.file(first.join("ns/__init__.pyi"), "interface");
        f.file(first.join("ns/left.py"), "left");
        f.file(second.join("ns/right.py"), "right");
        let resolver = SourceResolver::new([first, second]).unwrap();
        let namespace = resolver.resolve("ns").unwrap();
        assert_eq!(namespace.kind, SourceKind::Namespace);
        assert_eq!(namespace.namespace_portions.len(), 2);
        assert!(resolver.resolve("ns.left").is_ok());
        assert!(resolver.resolve("ns.right").is_ok());
    }
    #[test]
    fn bare_stub_is_distinct_from_missing_and_later_source_wins() {
        let f = Fixture::new();
        let first = f.root("first");
        let second = f.root("second");
        f.file(first.join("interface.pyi"), "interface");
        f.file(first.join("available.pyi"), "interface");
        f.file(second.join("available.py"), "source");
        f.file(first.join("plain.py"), "module");
        f.file(first.join("plain/child.py"), "unreachable");
        let resolver = SourceResolver::new([first, second]).unwrap();
        assert!(matches!(
            resolver.resolve("interface"),
            Err(ResolveError::StubOnly { .. })
        ));
        assert!(matches!(
            resolver.resolve("absent"),
            Err(ResolveError::Missing { .. })
        ));
        assert!(matches!(
            resolver.resolve("plain.child"),
            Err(ResolveError::Missing { .. })
        ));
        assert_eq!(
            resolver.resolve("available").unwrap().kind,
            SourceKind::Module
        );
        for name in [
            "",
            ".pkg",
            "pkg..child",
            "../escape",
            "pkg/child",
            "pkg\\child",
            "C:drive",
            "invalid-name",
        ] {
            assert!(
                matches!(
                    resolver.resolve(name),
                    Err(ResolveError::InvalidName { .. })
                ),
                "{name}"
            );
        }
    }
    #[test]
    fn source_names_preserve_case_and_unicode_without_alias_rewriting() {
        let f = Fixture::new();
        let root = f.root("root");
        f.file(root.join("Mixed.py"), "body");
        f.file(root.join("모듈.py"), "body");
        let resolver = SourceResolver::new([root]).unwrap();
        assert!(matches!(
            resolver.resolve("mixed"),
            Err(ResolveError::Missing { .. })
        ));
        assert_eq!(resolver.resolve("Mixed").unwrap().name, "Mixed");
        assert_eq!(resolver.resolve("모듈").unwrap().name, "모듈");
    }
    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_not_missing_and_cannot_fall_through_to_another_root() {
        let f = Fixture::new();
        let first = f.root("first");
        let second = f.root("second");
        let outside = f.root("outside");
        f.file(outside.join("escape.py"), "outside");
        f.file(second.join("escape.py"), "fallback");
        std::os::unix::fs::symlink(outside.join("escape.py"), first.join("escape.py")).unwrap();
        let resolver = SourceResolver::new([first, second]).unwrap();
        assert!(matches!(
            resolver.resolve("escape"),
            Err(ResolveError::OutsideRoot { .. })
        ));
    }
    #[test]
    fn sha256_matches_known_multi_block_vectors() {
        assert_eq!(
            sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        let f = Fixture::new();
        let million_a = "a".repeat(1_000_000);
        let known = "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0";
        assert_eq!(sha256(million_a.as_bytes()), known);
        let artifact = f.0.join("artifact");
        f.file(&artifact, &million_a);
        assert_eq!(sha256_file_size(&artifact).unwrap(), (known.into(), 1_000_000));
    }
    #[test]
    fn inventory_pins_contents_and_rejects_path_traversal_and_stubs_as_implementation() {
        let f = Fixture::new();
        let root = f.root("source");
        f.file(root.join("actual.py"), "value = 1\n");
        let inventory = f.0.join("inventory.json");
        let digest = sha256(b"value = 1\n");
        let tree = sha256(format!("source/actual.py\0{digest}\n").as_bytes());
        let mut value = serde_json::json!({"schema_version":1,"source_tree_sha256":tree,"roots":[{"id":"source","path":"source"}],"files":[{"root_id":"source","relative_path":"actual.py","sha256":digest,"kind":"python-source"}],"packages":[],"binary_extensions":[]});
        f.file(&inventory, &value.to_string());
        let loaded = SourceInventory::load(&inventory).unwrap();
        loaded.verify_sources().unwrap();
        assert_eq!(loaded.read_module("actual").unwrap().1, "value = 1\n");
        f.file(root.join("actual.py"), "value = 2\n");
        assert!(
            loaded
                .verify_sources()
                .unwrap_err()
                .contains("SHA256 mismatch")
        );
        assert!(loaded.read_module("actual").is_err());
        f.file(root.join("actual.py"), "value = 1\n");
        value["files"][0]["kind"] = "python-stub".into();
        f.file(&inventory, &value.to_string());
        assert!(
            SourceInventory::load(&inventory)
                .unwrap()
                .read_module("actual")
                .unwrap_err()
                .contains("not a Python implementation")
        );
        value["files"][0]["relative_path"] = "../outside.py".into();
        f.file(&inventory, &value.to_string());
        assert!(SourceInventory::load(&inventory).is_err());
    }

    #[test]
    fn binary_extension_with_stub_namespace_never_becomes_executable_namespace() {
        let f = Fixture::new();
        let root = f.root("source");
        f.file(root.join("nativepart/__init__.pyi"), "interface");
        let inventory = f.0.join("inventory.json");
        f.file(root.join("bare.pyi"), "interface");
        let value = serde_json::json!({"schema_version":1,"source_tree_sha256":sha256(b""),"roots":[{"id":"source","path":"source"}],"files":[],"packages":[],"binary_extensions":[{"path":"not-loaded.pyd","root_id":"source","relative_path":"nativepart.pyd","sha256":sha256(b"not a loadable library"),"kind":"binary-extension","module_name":"nativepart"},{"path":"missing.pyd","root_id":"source","relative_path":"missing.pyd","sha256":sha256(b"not loaded"),"kind":"binary-extension","module_name":"missing"},{"path":"bare.pyd","root_id":"source","relative_path":"bare.pyd","sha256":sha256(b"not loaded"),"kind":"binary-extension","module_name":"bare"}]});
        f.file(&inventory, &value.to_string());
        let loaded = SourceInventory::load(&inventory).unwrap();
        assert_eq!(
            loaded.resolver().resolve("nativepart").unwrap().kind,
            SourceKind::Namespace
        );
        assert!(
            loaded
                .read_module("nativepart")
                .unwrap_err()
                .contains("requires a native binary adapter")
        );
        for name in ["missing", "bare"] {
            assert!(
                loaded
                    .read_module(name)
                    .unwrap_err()
                    .contains("requires a native binary adapter")
            );
        }
    }

    fn ranked_inventory(
        f: &Fixture,
        roots: &[(&str, PathBuf)],
        sources: &[(&str, &str, &str)],
        binaries: Vec<serde_json::Value>,
    ) -> SourceInventory {
        let mut files = Vec::new();
        for (id, path, body) in sources {
            let root = &roots.iter().find(|(root, _)| root == id).unwrap().1;
            f.file(root.join(path), body);
            files.push(SourceFile {
                root_id: (*id).into(),
                relative_path: (*path).into(),
                sha256: sha256(body.as_bytes()),
                kind: "python-source".into(),
                package: None,
            });
        }
        let value = serde_json::json!({"schema_version":1,"source_tree_sha256":inventory_tree_digest(files.iter()),"roots":roots.iter().map(|(id,path)|serde_json::json!({"id":id,"path":path})).collect::<Vec<_>>(),"files":files.iter().map(|file|serde_json::json!({"root_id":file.root_id,"relative_path":file.relative_path,"sha256":file.sha256,"kind":file.kind})).collect::<Vec<_>>(),"packages":[],"binary_extensions":binaries});
        let path = f.0.join("ranked.json");
        f.file(&path, &value.to_string());
        SourceInventory::load(&path).unwrap()
    }
    fn recorded_binary(root: &str, relative: &str, module: &str) -> serde_json::Value {
        serde_json::json!({"root_id":root,"relative_path":relative,"module_name":module,"path":format!("inventory-only-{module}.pyd"),"sha256":sha256(b"not loaded"),"kind":"binary-extension"})
    }

    #[test]
    fn earlier_source_module_wins_over_later_canonical_binary_provider() {
        let f = Fixture::new();
        let first = f.root("first");
        let second = f.root("second");
        let binary = second.join("choice.pyd");
        f.file(&binary, "not a loadable library");
        let loaded = ranked_inventory(
            &f,
            &[("first", first), ("second", second)],
            &[("first", "choice.py", "first source")],
            vec![
                serde_json::json!({"path":binary,"module_name":"choice","sha256":sha256(b"not a loadable library"),"kind":"binary-extension"}),
            ],
        );
        loaded.verify_sources().unwrap();
        assert_eq!(loaded.read_module("choice").unwrap().1, "first source");
    }
    #[test]
    fn same_root_binary_module_precedes_source_module() {
        let f = Fixture::new();
        let root = f.root("root");
        let loaded = ranked_inventory(
            &f,
            &[("root", root)],
            &[("root", "choice.py", "source fallback")],
            vec![recorded_binary("root", "choice.pyd", "choice")],
        );
        assert!(
            loaded
                .read_module("choice")
                .unwrap_err()
                .contains("requires a native binary adapter")
        );
    }
    #[test]
    fn later_binary_provider_supersedes_earlier_namespace_portion() {
        let f = Fixture::new();
        let first = f.root("first");
        let second = f.root("second");
        f.file(first.join("choice/__init__.pyi"), "interface");
        let loaded = ranked_inventory(
            &f,
            &[("first", first), ("second", second)],
            &[],
            vec![recorded_binary("second", "choice.pyd", "choice")],
        );
        assert_eq!(
            loaded.resolver().resolve("choice").unwrap().kind,
            SourceKind::Namespace
        );
        assert!(
            loaded
                .read_module("choice")
                .unwrap_err()
                .contains("requires a native binary adapter")
        );
    }
    #[test]
    fn source_package_precedes_same_root_module_binary_and_later_package_binary() {
        let f = Fixture::new();
        let first = f.root("first");
        let second = f.root("second");
        let roots = [("first", first), ("second", second)];
        let sources = [("first", "choice/__init__.py", "source package")];
        let loaded = ranked_inventory(
            &f,
            &roots,
            &sources,
            vec![
                recorded_binary("first", "choice.pyd", "choice"),
                recorded_binary("second", "choice/__init__.pyd", "choice"),
            ],
        );
        assert_eq!(loaded.read_module("choice").unwrap().1, "source package");
        let loaded = ranked_inventory(
            &f,
            &roots,
            &sources,
            vec![recorded_binary("first", "choice/__init__.pyd", "choice")],
        );
        assert!(
            loaded
                .read_module("choice")
                .unwrap_err()
                .contains("requires a native binary adapter")
        );
    }
    #[test]
    fn selected_regular_package_excludes_child_binary_in_discarded_namespace() {
        let f = Fixture::new();
        let first = f.root("first");
        let second = f.root("second");
        f.file(first.join("ns/child.pyi"), "interface");
        let loaded = ranked_inventory(
            &f,
            &[("first", first), ("second", second)],
            &[
                ("second", "ns/__init__.py", "regular package"),
                ("second", "ns/child.py", "selected child"),
            ],
            vec![recorded_binary("first", "ns/child.pyd", "ns.child")],
        );
        assert_eq!(loaded.read_module("ns.child").unwrap().1, "selected child");
    }
    #[test]
    fn binary_parent_module_cannot_acquire_children_from_source_namespace() {
        let f = Fixture::new();
        let first = f.root("first");
        let second = f.root("second");
        let loaded = ranked_inventory(
            &f,
            &[("first", first), ("second", second)],
            &[("first", "parent/child.py", "unreachable child")],
            vec![recorded_binary("second", "parent.pyd", "parent")],
        );
        assert!(loaded.resolver().resolve("parent.child").is_ok());
        let error = loaded.read_module("parent.child").unwrap_err();
        assert!(
            error.contains("module parent requires a native binary adapter"),
            "{error}"
        );
    }

    #[test]
    fn canonical_binary_path_under_overlapping_roots_uses_active_search_parent() {
        let f = Fixture::new();
        let outer = f.root("outer");
        let inner = f.root("outer/inner");
        let binary = inner.join("choice.pyd");
        f.file(&binary, "not loaded");
        let loaded = ranked_inventory(
            &f,
            &[("outer", outer), ("inner", inner)],
            &[("inner", "choice.py", "source fallback")],
            vec![
                serde_json::json!({"path":binary,"module_name":"choice","sha256":sha256(b"not loaded"),"kind":"binary-extension"}),
            ],
        );
        assert!(
            loaded
                .read_module("choice")
                .unwrap_err()
                .contains("requires a native binary adapter")
        );
    }

    #[test]
    fn preceding_project_regular_provider_wins_over_inventory_binaries() {
        let f = Fixture::new();
        let project = f.root("project");
        let external = f.root("external");
        f.file(project.join("choice.py"), "project source");
        let loaded = ranked_inventory(
            &f,
            &[("external", external)],
            &[],
            vec![recorded_binary("external", "choice.pyd", "choice")],
        );
        let selected = loaded
            .resolve_with_preceding_roots("choice", [project.clone()])
            .unwrap();
        assert_eq!(selected.root, fs::canonicalize(project).unwrap());
        assert_eq!(selected.kind, SourceKind::Module);
    }

    #[test]
    fn composite_namespace_is_tentative_and_regular_parent_limits_children() {
        let f = Fixture::new();
        let project = f.root("project");
        let external = f.root("external");
        f.file(project.join("choice/local.py"), "discarded namespace child");
        f.file(project.join("owned/__init__.py"), "project package");
        let loaded = ranked_inventory(
            &f,
            &[("external", external.clone())],
            &[
                ("external", "choice/__init__.py", "external package"),
                ("external", "choice/remote.py", "remote child"),
                ("external", "owned/remote.py", "excluded child"),
            ],
            vec![recorded_binary(
                "external",
                "owned/native.pyd",
                "owned.native",
            )],
        );
        let selected = loaded
            .resolve_with_preceding_roots("choice.remote", [project.clone()])
            .unwrap();
        assert_eq!(selected.root, fs::canonicalize(external).unwrap());
        for name in ["choice.local", "owned.remote", "owned.native"] {
            assert!(matches!(
                loaded.resolve_with_preceding_roots(name, [project.clone()]),
                Err(InventoryResolveError::Source(ResolveError::Missing { .. }))
            ));
        }
    }

    #[test]
    fn composite_binary_supersedes_project_namespace_and_keeps_error_classification() {
        let f = Fixture::new();
        let project = f.root("project");
        let external = f.root("external");
        f.file(project.join("choice/child.py"), "unreachable child");
        f.file(project.join("bare.pyi"), "interface");
        let loaded = ranked_inventory(
            &f,
            &[("external", external)],
            &[],
            vec![recorded_binary("external", "choice.pyd", "choice")],
        );
        for name in ["choice", "choice.child"] {
            assert!(matches!(
                loaded.resolve_with_preceding_roots(name, [project.clone()]),
                Err(InventoryResolveError::Inventory(error)) if error.contains("native binary adapter")
            ));
        }
        assert!(matches!(
            loaded.resolve_with_preceding_roots("missing", [project.clone()]),
            Err(InventoryResolveError::Source(ResolveError::Missing { .. }))
        ));
        assert!(matches!(
            loaded.resolve_with_preceding_roots("bare", [project.clone()]),
            Err(InventoryResolveError::Source(ResolveError::StubOnly { .. }))
        ));
        assert!(matches!(
            loaded.resolve_with_preceding_roots("../choice", [project]),
            Err(InventoryResolveError::Source(
                ResolveError::InvalidName { .. }
            ))
        ));
    }

    #[test]
    fn composite_root_dedup_preserves_binary_precedence_and_stub_fallback() {
        let f = Fixture::new();
        let project = f.root("project");
        let external = f.root("external");
        f.file(project.join("fallback.pyi"), "interface");
        let loaded = ranked_inventory(
            &f,
            &[("project", project.clone()), ("external", external.clone())],
            &[
                ("project", "choice.py", "source fallback"),
                ("external", "fallback.py", "implementation"),
            ],
            vec![recorded_binary("project", "choice.pyd", "choice")],
        );
        assert!(matches!(
            loaded.resolve_with_preceding_roots("choice", [project.clone()]),
            Err(InventoryResolveError::Inventory(_))
        ));
        let selected = loaded
            .resolve_with_preceding_roots("fallback", [project])
            .unwrap();
        assert_eq!(selected.root, fs::canonicalize(external).unwrap());
        assert_eq!(loaded.read_module("fallback").unwrap().1, "implementation");
    }
}
