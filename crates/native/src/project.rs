//! Resolution of unconditional, project-local source imports.
use crate::{CompileOptions, Diagnostic, Span, hir, parse_source};
use rustpython_ast::{self as py, Fold, Ranged, fold, text_size::{TextRange, TextSize}};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub struct SourceOrigin {
    pub path: String,
    start: u32,
    pub first_line: u32,
    pub sha256: String,
}

pub struct ProjectSources {
    pub combined: String,
    pub origins: Vec<SourceOrigin>,
}

impl ProjectSources {
    pub fn locate(&self, mut diagnostic: Diagnostic) -> String {
        let index = self.origins.partition_point(|origin| origin.start <= diagnostic.span.0) - 1;
        let origin = &self.origins[index];
        diagnostic.span.0 -= origin.start;
        let end = self.origins.get(index + 1).map_or(self.combined.len(), |next| next.start as usize);
        diagnostic.located(&origin.path, &self.combined[origin.start as usize..end])
    }

    fn push(&mut self, path: String, source: &str) -> Result<u32, String> {
        let start = u32::try_from(self.combined.len()).map_err(|_| "project source is too large")?;
        let size = u32::try_from(source.len()).map_err(|_| "project source is too large")?;
        start.checked_add(size).and_then(|end| end.checked_add(1)).ok_or("project source is too large")?;
        let first_line = self.combined.bytes().filter(|&byte| byte == b'\n').count() as u32 + 1;
        let sha256 = format!("{:x}", Sha256::digest(source.as_bytes()));
        self.origins.push(SourceOrigin { path, start, first_line, sha256 });
        self.combined.push_str(source);
        Ok(start)
    }
}

type Names = BTreeMap<String, String>;
type ResolvedModule = (PathBuf, Names);

struct Loader {
    root: PathBuf,
    sources: ProjectSources,
    visiting: BTreeSet<PathBuf>,
    ready: BTreeMap<PathBuf, Names>,
    execution: py::Suite,
}

pub fn analyze(path: &Path, source: String, options: CompileOptions)
    -> Result<(hir::Program, ProjectSources), String>
{
    let name = path.to_string_lossy().into_owned();
    let statements = parse_source(&source, &name).map_err(|error| error.located(&name, &source))?;
    if !statements.iter().any(|stmt| matches!(stmt, py::Stmt::Import(_) | py::Stmt::ImportFrom(_))) {
        let hir = hir::lower(&statements, options).map_err(|error| error.located(&name, &source))?;
        let sha256 = format!("{:x}", Sha256::digest(source.as_bytes()));
        return Ok((hir, ProjectSources {
            combined: source, origins: vec![SourceOrigin { path: name, start: 0, first_line: 1, sha256 }],
        }));
    }
    let entry = fs::canonicalize(path).map_err(|error| format!("{name}: {error}"))?;
    let mut loader = Loader {
        root: entry.parent().ok_or("entry file has no project root")?.to_owned(),
        sources: ProjectSources { combined: String::new(), origins: Vec::new() },
        visiting: BTreeSet::from([entry.clone()]),
        ready: BTreeMap::new(),
        execution: Vec::new(),
    };
    loader.module(&name, &source, statements, true)?;
    let hir = hir::lower(&loader.execution, options).map_err(|error| loader.sources.locate(error))?;
    Ok((hir, loader.sources))
}

fn import_error(at: u32, message: &str) -> Diagnostic {
    Diagnostic::new("E1731 StaticImport", Span(at), message)
}

impl Loader {
    fn open(&mut self, module: &str, at: u32) -> Result<ResolvedModule, String> {
        let fail = |message| self.sources.locate(import_error(at, message));
        if module.is_empty() || module.contains('.') {
            return Err(fail("expected a single project-local source module name"));
        }
        let requested = self.root.join(format!("{module}.py"));
        if self.root.join(module).join("__init__.py").is_file() {
            return Err(fail("package imports are outside the supported source module scope"));
        }
        let path = fs::canonicalize(requested).map_err(|_| fail("project source module was not found"))?;
        if !path.starts_with(&self.root) || !path.is_file() {
            return Err(fail("import must resolve to a source file inside the project root"));
        }
        if let Some(exports) = self.ready.get(&path) {
            return Ok((path, exports.clone()));
        }
        if self.visiting.contains(&path) {
            return Err(fail("cyclic source imports are unsupported"));
        }
        if self.visiting.len() >= 32 || self.sources.origins.len() >= 128 {
            return Err(fail("project source import depth or file count exceeds the supported limit"));
        }
        self.visiting.insert(path.clone());
        let name = path.to_string_lossy().into_owned();
        let source = fs::read_to_string(&path).map_err(|error| format!("{name}: {error}"))?;
        let statements = parse_source(&source, &name).map_err(|error| error.located(&name, &source))?;
        let exports = self.module(&name, &source, statements, false)?;
        self.visiting.remove(&path);
        self.ready.insert(path.clone(), exports.clone());
        Ok((path, exports))
    }

    fn module(&mut self, name: &str, source: &str, statements: py::Suite, entry: bool)
        -> Result<Names, String>
    {
        if !self.sources.combined.is_empty() {
            self.sources.combined.push('\n');
        }
        let start = self.sources.push(name.to_owned(), source)?;
        let mut bindings = BTreeSet::new();
        hir::collect_bindings(&statements, &mut bindings);
        let mut scope = Scope {
            start: TextSize::from(start),
            names: bindings.iter().map(|name| {
                (name.clone(), if entry { name.clone() } else { format!("@{start}.{name}") })
            }).collect(),
            aliases: Names::new(), modules: BTreeMap::new(), locals: BTreeSet::new(),
        };
        let mut exports = Names::new();
        for statement in statements {
            match statement {
                py::Stmt::Import(import) => {
                    for alias in import.names {
                        let local = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
                        let at = start + u32::from(alias.start());
                        self.check_alias(bindings.contains(local) || scope.aliases.contains_key(local), at)?;
                        let imported = self.open(alias.name.as_str(), at)?;
                        self.check_alias(scope.modules.get(local).is_some_and(|prior| prior.0 != imported.0), at)?;
                        scope.modules.insert(local.to_owned(), imported);
                    }
                }
                py::Stmt::ImportFrom(import) => {
                    let at = start + u32::from(import.start());
                    let fail = |message| self.sources.locate(import_error(at, message));
                    let base = import.module.filter(|_| import.level.is_none_or(|level| level.to_u32() == 0))
                        .ok_or_else(|| fail("relative imports are outside the source module scope"))?;
                    let (_, imported) = self.open(base.as_str(), at)?;
                    for alias in import.names {
                        let local = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
                        self.check_alias(bindings.contains(local) || scope.modules.contains_key(local), at)?;
                        let target = imported.get(alias.name.as_str()).ok_or_else(|| {
                            self.sources.locate(import_error(at, "imported member has no proven initialized binding"))
                        })?;
                        self.check_alias(scope.aliases.get(local).is_some_and(|prior| prior != target), at)?;
                        scope.aliases.insert(local.to_owned(), target.clone());
                        exports.insert(local.to_owned(), target.clone());
                    }
                }
                mut stmt => {
                    let initialized = match &mut stmt {
                        py::Stmt::FunctionDef(def) => Some(def.name.to_string()),
                        py::Stmt::ClassDef(def) => Some(def.name.to_string()),
                        py::Stmt::Assign(assign) => match assign.targets.as_slice() {
                            [py::Expr::Name(name)] => Some(name.id.to_string()),
                            _ => None,
                        },
                        py::Stmt::AnnAssign(assign) if assign.value.is_some() => match &*assign.target {
                            py::Expr::Name(name) => Some(name.id.to_string()),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(name) = &initialized {
                        let target = &scope.names[name];
                        match &mut stmt {
                            py::Stmt::FunctionDef(def) => def.name = target.as_str().into(),
                            py::Stmt::ClassDef(def) => def.name = target.as_str().into(),
                            _ => {}
                        }
                        exports.insert(name.clone(), target.clone());
                    }
                    let lower = scope.fold_stmt(stmt).map_err(|error| self.sources.locate(error))?;
                    self.execution.push(lower);
                }
            }
        }
        Ok(exports)
    }

    fn check_alias(&self, rebound: bool, at: u32) -> Result<(), String> {
        if rebound {
            return Err(self.sources.locate(import_error(at, "project import alias cannot be rebound")));
        }
        Ok(())
    }
}

struct Scope {
    start: TextSize,
    names: Names,
    aliases: Names,
    modules: BTreeMap<String, ResolvedModule>,
    locals: BTreeSet<String>,
}

impl Fold<TextRange> for Scope {
    type TargetU = TextRange;
    type Error = Diagnostic;
    type UserContext = ();

    fn will_map_user(&mut self, _: &TextRange) {}

    fn map_user(&mut self, range: TextRange, _: ()) -> Result<TextRange, Diagnostic> {
        Ok(TextRange::new(self.start + range.start(), self.start + range.end()))
    }

    fn fold_stmt(&mut self, stmt: py::Stmt) -> Result<py::Stmt, Diagnostic> {
        if matches!(stmt, py::Stmt::Import(_) | py::Stmt::ImportFrom(_)) {
            return Err(import_error(u32::from(self.start + stmt.start()),
                "project import must execute at module top level"));
        }
        fold::fold_stmt(self, stmt)
    }

    fn fold_expr(&mut self, mut value: py::Expr) -> Result<py::Expr, Diagnostic> {
        match &mut value {
            py::Expr::Name(name) if !self.locals.contains(name.id.as_str()) => {
                if let Some(target) = self.aliases.get(name.id.as_str()).or_else(|| self.names.get(name.id.as_str())) {
                    name.id = target.as_str().into();
                }
            }
            py::Expr::Attribute(attr) if let py::Expr::Name(base) = &*attr.value
                && !self.locals.contains(base.id.as_str())
                && let Some((_, exports)) = self.modules.get(base.id.as_str()) =>
            {
                let target = exports.get(attr.attr.as_str())
                    .filter(|_| attr.ctx == py::ExprContext::Load)
                    .ok_or_else(|| import_error(u32::from(self.start + attr.start()),
                        "module member requires a proven initialized read-only binding"))?;
                value = py::Expr::Name(py::ExprName {
                    range: attr.range, id: target.as_str().into(), ctx: attr.ctx,
                });
            }
            _ => {}
        }
        fold::fold_expr(self, value)
    }

    fn fold_stmt_function_def(&mut self, mut def: py::StmtFunctionDef)
        -> Result<py::StmtFunctionDef, Diagnostic>
    {
        let mut locals = BTreeSet::new();
        hir::collect_bindings(&def.body, &mut locals);
        locals.extend(def.args.posonlyargs.iter().chain(&def.args.args).chain(&def.args.kwonlyargs)
            .map(|arg| arg.def.arg.to_string()));
        locals.extend(def.args.vararg.iter().chain(&def.args.kwarg).map(|arg| arg.arg.to_string()));
        let body = std::mem::take(&mut def.body);
        let mut def = fold::fold_stmt_function_def(self, def)?;
        let previous = std::mem::replace(&mut self.locals, locals);
        let result = self.fold(body);
        self.locals = previous;
        def.body = result?;
        Ok(def)
    }

    fn fold_stmt_class_def(&mut self, mut def: py::StmtClassDef) -> Result<py::StmtClassDef, Diagnostic> {
        let mut member_names = BTreeSet::new();
        for stmt in &def.body {
            if let py::Stmt::AnnAssign(field) = stmt && let py::Expr::Name(name) = &*field.target {
                member_names.insert(name.id.to_string());
            }
        }
        let body = std::mem::take(&mut def.body);
        let mut def = fold::fold_stmt_class_def(self, def)?;
        def.body = body.into_iter().map(|mut member| {
            // A class field target is a member name; its annotation still uses module bindings.
            if let py::Stmt::AnnAssign(field) = &mut member
                && let py::Expr::Name(name) = &*field.target
                && member_names.contains(name.id.as_str())
            {
                let original = name.id.clone();
                let mut lowered = self.fold_stmt(member)?;
                if let py::Stmt::AnnAssign(field) = &mut lowered
                    && let py::Expr::Name(name) = &mut *field.target
                {
                    name.id = original;
                }
                return Ok(lowered);
            }
            self.fold_stmt(member)
        }).collect::<Result<_, _>>()?;
        Ok(def)
    }
}
