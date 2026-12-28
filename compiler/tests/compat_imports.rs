#![feature(rustc_private)]
use pyrustc::compat_imports::{
    self, ChildCandidate, GraphLimits, ImportKind, ScopeKind, SourceOrigin,
};
use pyrustc::package_sources::{SourceInventory, SourceKind, sha256};
use rustpython_parser::ast;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture(PathBuf);

#[test]
fn configured_numeric_modules_preserve_real_names_source_and_path_boundaries() {
    let f=Fixture::new();
    let entry=f.entry("pass\n");
    f.write("project/articles/__init__.py", "");
    f.write("project/articles/migrations/__init__.py", "");
    let original="value = 42\n";
    f.write("project/articles/migrations/0001_initial.py",original);
    let includes=vec!["articles.migrations.0001_initial".into()];
    let graph=compat_imports::load_project_with_modules(&entry,None,GraphLimits::default(),&includes).unwrap();
    let module=graph.module("articles.migrations.0001_initial").unwrap();
    assert_eq!(module.source,original);
    assert_eq!(module.name,"articles.migrations.0001_initial");
    assert_eq!(module.package,"articles.migrations");
    assert!(module.path.ends_with("0001_initial.py"));
    for name in ["articles.migrations.0001/escape","articles.migrations.0001\\escape","articles..0001_initial","../escape","C:drive",""] {
        let error=compat_imports::load_project_with_modules(&entry,None,GraphLimits::default(),&[name.into()]).err().unwrap();
        assert!(error[0].message.contains("invalid --include-module"),"{name}");
    }
    let static_entry=f.entry("import articles.migrations.0001_initial\n");
    assert!(compat_imports::load_project(&static_entry,None).is_err());
}

#[test]
fn configured_numeric_module_resolution_also_verifies_external_inventory_bytes() {
    let f=Fixture::new();
    let entry=f.entry("pass\n");
    let original="raise RuntimeError('source must not execute during collection')\n";
    let inventory=f.inventory(&[("pkg/__init__.py",""),("pkg/0002_seed.py",original)],serde_json::json!([]));
    let includes=vec!["pkg.0002_seed".into()];
    let graph=compat_imports::load_project_with_modules(&entry,Some(&inventory),GraphLimits::default(),&includes).unwrap();
    let module=graph.module("pkg.0002_seed").unwrap();
    assert_eq!(module.source,original);
    assert_eq!(module.source_sha256,sha256(original.as_bytes()));
    f.write("external/pkg/0002_seed.py","value = 7\n");
    assert!(compat_imports::load_project_with_modules(&entry,Some(&inventory),GraphLimits::default(),&includes).is_err());
}

#[test]
fn generic_class_intrinsic_registers_actual_typing_source_without_synthetic_imports_or_initialization()
 {
    let f = Fixture::new();
    let original =
        "class Recursive[T]: pass\nraise RuntimeError('build must not execute this source')\n";
    f.write("project/typing.py", original);
    let entry = f.entry("class Example[T]: pass\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert_eq!(graph.modules.len(), 2);
    assert_eq!(graph.module("typing").unwrap().source, original);
    assert_eq!(
        graph.module("typing").unwrap().origin,
        SourceOrigin::Project
    );
    assert!(graph.modules.iter().all(|module| module.imports.is_empty()));
    assert!(graph.pending_imports.is_empty());
    let ast::Stmt::ClassDef(node) = &graph.modules[graph.entry].body[0] else {
        panic!()
    };
    assert_eq!(node.type_params.len(), 1);
}
#[test]
fn unexecuted_generic_class_missing_dependency_is_deferred_at_its_original_source_but_function_has_none()
 {
    let f = Fixture::new();
    let entry = f.entry("if False:\n    class Example[T]: pass\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert_eq!(graph.modules.len(), 1);
    assert!(graph.modules[graph.entry].imports.is_empty());
    let failure = &graph.pending_imports["typing"];
    assert_eq!(failure.kind, compat_imports::ImportFailureKind::Missing);
    assert!(
        failure.message.contains("main.py:2:5"),
        "{}",
        failure.message
    );
    let f = Fixture::new();
    let entry = f.entry("def generic[T](): return T\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert!(graph.pending_imports.is_empty());
    assert!(graph.module("typing").is_none());
}
#[test]
fn implicit_generic_class_dependency_verifies_inventory_hash_and_keeps_resource_limits_hard() {
    let f = Fixture::new();
    let inventory = f.inventory(
        &[("typing.py", "class Example: pass\n")],
        serde_json::json!([]),
    );
    let entry = f.entry("class Example[T]: pass\n");
    let graph = compat_imports::load_project(&entry, Some(&inventory)).unwrap();
    assert_eq!(
        graph.module("typing").unwrap().origin,
        SourceOrigin::PinnedInventory
    );
    f.write("external/typing.py", "# changed after pin\n");
    let graph = compat_imports::load_project(&entry, Some(&inventory)).unwrap();
    assert!(
        graph.pending_imports["typing"]
            .message
            .contains("source SHA256 mismatch")
    );
    assert!(graph.module("typing").is_none());
    let f = Fixture::new();
    f.write("project/typing.py", "value=1\n");
    let entry = f.entry("class Example[T]:pass\n");
    let errors = compat_imports::load_project_with_limits(
        &entry,
        None,
        GraphLimits {
            max_modules: 1,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(errors.iter().any(|error| error.message.contains("limit")));
}

#[test]
fn native_http_server_provider_preserves_project_source_precedence() {
    let fixture = Fixture::new();
    let entry = fixture.entry("from pyrustc_web import serve_asgi, serve_wsgi\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    let module = &graph.modules[graph.by_name["pyrustc_web"]];
    assert_eq!(
        module.native_provider,
        Some(compat_imports::NativeProvider::CompatWeb)
    );
    assert_eq!(module.kind, SourceKind::Module);
    assert!(module.source.is_empty() && module.body.is_empty());
    let original = "serve_asgi = 10\nserve_wsgi = 20\n";
    fixture.write("project/pyrustc_web.py", original);
    let graph = compat_imports::load_project(&entry, None).unwrap();
    let module = &graph.modules[graph.by_name["pyrustc_web"]];
    assert_eq!(module.native_provider, None);
    assert_eq!(module.origin, SourceOrigin::Project);
    assert_eq!(module.source, original);
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "pyrustc-compat-imports-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(path.join("project")).unwrap();
        fs::create_dir_all(path.join("external")).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, source: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, source).unwrap();
        path
    }
    fn entry(&self, source: &str) -> PathBuf {
        self.write("project/main.py", source)
    }
    fn inventory(&self, files: &[(&str, &str)], binaries: serde_json::Value) -> SourceInventory {
        let mut files = files.to_vec();
        files.sort_by_key(|(name, _)| *name);
        let mut records = Vec::new();
        let mut tree = String::new();
        for (name, source) in files {
            self.write(&format!("external/{name}"), source);
            let digest = sha256(source.as_bytes());
            tree.push_str(&format!("external/{name}\0{digest}\n"));
            records.push(serde_json::json!({"root_id":"external","relative_path":name,"kind":"python-source","sha256":digest}));
        }
        let path=self.write("inventory.json", &serde_json::json!({"schema_version":1,"roots":[{"id":"external","path":"external"}],"files":records,"source_tree_sha256":sha256(tree.as_bytes()),"packages":[],"binary_extensions":binaries}).to_string());
        SourceInventory::load(&path).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if !std::thread::panicking()
            && self.0.parent() == Some(std::env::temp_dir().as_path())
            && self
                .0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("pyrustc-compat-imports-")
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[test]
fn preserves_original_names_ast_and_import_binding_targets_without_executing_source() {
    let f = Fixture::new();
    f.write(
        "project/package/__init__.py",
        "raise RuntimeError('not executed at build time')\n",
    );
    f.write(
        "project/package/child.py",
        "def original(value):\n    return value\n",
    );
    let entry = f.entry("import package.child\nimport package.child as renamed\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert_eq!(graph.modules.len(), 3);
    let module = graph.module("package.child").unwrap();
    assert_eq!(module.package, "package");
    let ast::Stmt::FunctionDef(function) = &module.body[0] else {
        panic!()
    };
    assert_eq!(function.name.as_str(), "original");
    assert_eq!(module.source, "def original(value):\n    return value\n");
    let entry = &graph.modules[graph.entry];
    let ImportKind::Import(first) = &entry.imports[0].kind else {
        panic!()
    };
    let ImportKind::Import(second) = &entry.imports[1].kind else {
        panic!()
    };
    assert_eq!(first[0].binding, "package");
    assert_eq!(
        graph.modules[first[0].bound_module.unwrap()].name,
        "package"
    );
    assert_eq!(second[0].binding, "renamed");
    assert_eq!(second[0].bound_module, Some(module.id));
}

#[test]
fn entry_and_named_import_of_same_file_have_distinct_module_cache_keys() {
    let f = Fixture::new();
    let entry = f.entry("import main\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert_eq!(graph.modules.len(), 2);
    let script = graph.module("__main__").unwrap();
    let imported = graph.module("main").unwrap();
    assert_ne!(script.id, imported.id);
    assert_eq!(script.path, imported.path);
    assert_eq!(script.package, "");
    assert_eq!(imported.package, "");
}

#[test]
fn relative_imports_and_child_candidates_preserve_runtime_attribute_first_choice() {
    let f = Fixture::new();
    f.write("project/pkg/__init__.py", "answer = 42\n");
    f.write(
        "project/pkg/child.py",
        "from . import answer, sibling as local\n",
    );
    f.write("project/pkg/sibling.py", "value = 3\n");
    let entry = f.entry("from pkg import child as alias\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    let child = graph.module("pkg.child").unwrap();
    let ImportKind::From {
        base,
        level,
        original_module,
        names,
        ..
    } = &child.imports[0].kind
    else {
        panic!()
    };
    assert_eq!(graph.modules[base.unwrap()].name, "pkg");
    assert_eq!(*level, 1);
    assert_eq!(*original_module, None);
    assert_eq!(names[0].name, "answer");
    assert_eq!(names[0].child, ChildCandidate::Missing);
    assert_eq!(names[1].binding, "local");
    let ChildCandidate::Module(id) = names[1].child else {
        panic!()
    };
    assert_eq!(graph.modules[id].name, "pkg.sibling");
}

#[test]
fn iterative_graph_handles_deep_cycles_on_a_small_stack() {
    let f = Fixture::new();
    for index in 0..128 {
        f.write(
            &format!("project/m{index}.py"),
            &format!("import m{}\n", (index + 1) % 128),
        );
    }
    let entry = f.entry("import m0\n");
    let graph = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(move || compat_imports::load_project(&entry, None).unwrap())
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(graph.modules.len(), 129);
    assert_eq!(graph.by_name.len(), 129);
}

#[test]
fn nested_scopes_conditions_and_star_imports_remain_original_import_sites() {
    let f = Fixture::new();
    f.write("project/dependency.py", "__all__ = ['value']\nvalue = 1\n");
    let entry=f.entry("def outer():\n    if True:\n        from dependency import value as local\nclass C:\n    import dependency\nfrom dependency import *\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    let imports = &graph.modules[graph.entry].imports;
    assert_eq!(imports.len(), 3);
    assert_eq!(imports[0].scope.scopes[0].0, ScopeKind::Function);
    assert_eq!(imports[0].scope.scopes[0].1, "outer");
    assert!(imports[0].scope.conditional);
    assert_eq!(imports[1].scope.scopes[0].0, ScopeKind::Class);
    assert!(!imports[1].scope.conditional);
    let ImportKind::From { names, .. } = &imports[2].kind else {
        panic!()
    };
    assert_eq!(names[0].name, "*");
    assert_eq!(names[0].child, ChildCandidate::Missing);
}

#[test]
fn namespace_parts_combine_and_inventory_implementations_keep_hash_pins() {
    let f = Fixture::new();
    f.write("project/ns/local.py", "value = 1\n");
    let inventory = f.inventory(&[("ns/remote.py", "value = 2\n")], serde_json::json!([]));
    let entry = f.entry("import ns.local\nimport ns.remote\n");
    let graph = compat_imports::load_project(&entry, Some(&inventory)).unwrap();
    let ns = graph.module("ns").unwrap();
    assert_eq!(ns.kind, SourceKind::Namespace);
    assert_eq!(ns.search_paths.len(), 2);
    let remote = graph.module("ns.remote").unwrap();
    assert_eq!(remote.origin, SourceOrigin::PinnedInventory);
    assert_eq!(remote.source_sha256, sha256(b"value = 2\n"));
    f.write("external/ns/remote.py", "value = 99\n");
    let graph = compat_imports::load_project(&entry, Some(&inventory)).unwrap();
    assert!(
        graph
            .pending_imports
            .values()
            .any(|error| error.message.contains("source SHA256 mismatch"))
    );
}

#[test]
fn regular_package_boundaries_and_later_provider_precedence_match_inventory_resolver() {
    let f = Fixture::new();
    f.write("project/ns/local.py", "value = 1\n");
    f.write("project/owned/__init__.py", "");
    let inventory = f.inventory(
        &[
            ("ns/__init__.py", ""),
            ("ns/remote.py", "value = 2\n"),
            ("owned/remote.py", "value = 3\n"),
        ],
        serde_json::json!([]),
    );
    let entry = f.entry("import ns.remote\n");
    let graph = compat_imports::load_project(&entry, Some(&inventory)).unwrap();
    assert_eq!(
        graph.module("ns").unwrap().origin,
        SourceOrigin::PinnedInventory
    );
    f.entry("import ns.local\nimport owned.remote\n");
    let graph = compat_imports::load_project(&entry, Some(&inventory)).unwrap();
    for name in ["ns.local", "owned.remote"] {
        assert!(
            graph
                .pending_imports
                .values()
                .any(|error| error.message.contains(name) && error.message.contains("absent")),
            "{graph:?}"
        );
    }
}

#[test]
fn missing_imports_and_binary_extensions_have_source_locations_without_fake_modules() {
    let f = Fixture::new();
    let inventory=f.inventory(&[],serde_json::json!([{"path":"not-loaded.pyd","root_id":"external","relative_path":"nativepart.pyd","module_name":"nativepart","sha256":sha256(b"inventory only"),"kind":"binary-extension"}]));
    let entry = f.entry("# source location\nimport _pyrustc_test_missing_module\nimport nativepart\n");
    let graph = compat_imports::load_project(&entry, Some(&inventory)).unwrap();
    assert!(
        graph
            .pending_imports
            .values()
            .any(|error| error.message.contains("main.py:2:1")
                && error.message.contains("_pyrustc_test_missing_module")
                && error.message.contains("absent")),
        "{graph:?}"
    );
    assert!(
        graph
            .pending_imports
            .values()
            .any(|error| error.message.contains("main.py:3:1")
                && error.message.contains("native binary adapter")),
        "{graph:?}"
    );
}

#[test]
fn syntax_errors_report_imported_source_file_and_relative_entry_imports_fail() {
    let f = Fixture::new();
    let broken = f.write("project/broken.py", "# source location\nvalue = (\n");
    let entry = f.entry("import broken\n");
    let errors = compat_imports::load_project(&entry, None).unwrap_err();
    assert!(
        errors.iter().any(
            |error| Path::new(&error.filename) == fs::canonicalize(&broken).unwrap()
                && error.line >= 2
        ),
        "{errors:?}"
    );
    f.entry("from . import broken\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert!(
        graph.modules[graph.entry].imports[0]
            .pending
            .iter()
            .any(|error| error.name.is_none() && error.message.contains("no known parent package")),
        "{graph:?}"
    );
}

#[test]
fn resource_limit_is_explicit_and_not_a_recursive_import_depth_limit() {
    let f = Fixture::new();
    f.write("project/a.py", "import b\n");
    f.write("project/b.py", "import c\n");
    f.write("project/c.py", "pass\n");
    let entry = f.entry("import a\n");
    let errors =
        compat_imports::load_project_with_limits(&entry, None, GraphLimits { max_modules: 3 })
            .unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("module limit (3)")
                && error.filename.ends_with("b.py")),
        "{errors:?}"
    );
}

#[test]
fn entry_module_cache_cannot_acquire_children_from_a_same_name_package() {
    let f = Fixture::new();
    f.write("project/__main__/__init__.py", "");
    f.write("project/__main__/child.py", "value = 1\n");
    let entry = f.entry("import __main__.child\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert!(
        graph
            .pending_imports
            .values()
            .any(|error| error.message.contains("__main__")
                && error.message.contains("not a package")),
        "{graph:?}"
    );
}

#[test]
fn potential_child_parse_failure_is_deferred_until_the_attribute_fallback_is_needed() {
    let f = Fixture::new();
    f.write("project/pkg/__init__.py", "child = 42\n");
    let broken = f.write("project/pkg/child.py", "# original position\nvalue = (\n");
    let entry = f.entry("from pkg import child\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert!(graph.module("pkg.child").is_none());
    let ImportKind::From { names, .. } = &graph.modules[graph.entry].imports[0].kind else {
        panic!()
    };
    let ChildCandidate::Unavailable(boundary) = &names[0].child else {
        panic!()
    };
    assert!(boundary.contains("child.py:3:1"), "{boundary}");
    // A direct import still requires the child implementation and reports its
    // original file, not an enclosing from-import's location.
    f.entry("import pkg.child\n");
    let errors = compat_imports::load_project(&entry, None).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| Path::new(&error.filename) == fs::canonicalize(&broken).unwrap()),
        "{errors:?}"
    );
}

#[test]
fn potential_child_hash_failure_is_deferred_without_compiling_unverified_bytes() {
    let f = Fixture::new();
    let inventory = f.inventory(
        &[
            ("pkg/__init__.py", "child = 42\n"),
            ("pkg/child.py", "value = 1\n"),
        ],
        serde_json::json!([]),
    );
    f.write("external/pkg/child.py", "value = 99\n");
    let entry = f.entry("from pkg import child\n");
    let graph = compat_imports::load_project(&entry, Some(&inventory)).unwrap();
    assert!(graph.module("pkg.child").is_none());
    let ImportKind::From { names, .. } = &graph.modules[graph.entry].imports[0].kind else {
        panic!()
    };
    assert!(
        matches!(&names[0].child, ChildCandidate::Unavailable(boundary) if boundary.contains("source SHA256 mismatch"))
    );
    f.entry("import pkg.child\n");
    let graph = compat_imports::load_project(&entry, Some(&inventory)).unwrap();
    assert!(
        graph
            .pending_imports
            .values()
            .any(|error| error.message.contains("source SHA256 mismatch"))
    );
}

#[test]
fn builtin_provider_is_explicit_native_and_precedes_project_files_without_faking_other_modules() {
    let f = Fixture::new();
    f.write(
        "project/builtins.py",
        "raise RuntimeError('not the native builtin provider')\n",
    );
    let entry = f.entry("import builtins\nfrom builtins import print\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    let builtin = graph.module("builtins").unwrap();
    assert_eq!(
        builtin.native_provider,
        Some(compat_imports::NativeProvider::Builtins)
    );
    assert_eq!(builtin.origin, SourceOrigin::Native);
    assert!(
        builtin.source.is_empty() && builtin.body.is_empty() && builtin.source_sha256.is_empty()
    );
    assert_eq!(builtin.path, PathBuf::from("<native:builtins>"));
    f.entry("import _pyrustc_test_missing_module\n");
    assert!(
        compat_imports::load_project(&entry, None)
            .unwrap()
            .pending_imports
            .values()
            .any(|error| error.message.contains("_pyrustc_test_missing_module") && error.message.contains("absent"))
    );
}

#[test]
fn actual_time_builtin_provider_precedes_invalid_project_source() {
    let f=Fixture::new();
    f.write("project/time.py","def invalid syntax !!!\n");
    let entry=f.entry("import time\nfrom time import monotonic\n");
    let graph=compat_imports::load_project(&entry,None).unwrap();
    let module=graph.module("time").unwrap();
    assert_eq!(module.native_provider,Some(compat_imports::NativeProvider::Time));
    assert_eq!(module.origin,SourceOrigin::Native);
    assert_eq!(module.path,PathBuf::from("<native:time>"));
    assert!(module.body.is_empty()&&module.source.is_empty()&&module.source_sha256.is_empty());
    assert!(graph.pending_imports.is_empty());
}

#[test]
fn sqlite_extension_adapter_preserves_project_source_precedence() {
    let f = Fixture::new();
    let entry = f.entry("import _sqlite3\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    let sqlite = graph.module("_sqlite3").unwrap();
    assert_eq!(sqlite.native_provider, Some(compat_imports::NativeProvider::Sqlite));
    assert_eq!(sqlite.origin, SourceOrigin::Native);

    let source = "marker = 42\n";
    f.write("project/_sqlite3.py", source);
    let graph = compat_imports::load_project(&entry, None).unwrap();
    let sqlite = graph.module("_sqlite3").unwrap();
    assert_eq!(sqlite.native_provider, None);
    assert_eq!(sqlite.origin, SourceOrigin::Project);
    assert_eq!(sqlite.source, source);
}

#[test]
fn sys_is_a_core_builtin_but_project_importlib_source_keeps_precedence() {
    let f = Fixture::new();
    f.write(
        "project/sys.py",
        "raise RuntimeError('not the native builtin')\n",
    );
    f.write("project/importlib.py", "marker = 42\n");
    let entry = f.entry("import sys\nimport importlib\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert_eq!(
        graph.module("sys").unwrap().native_provider,
        Some(compat_imports::NativeProvider::Sys)
    );
    let importlib = graph.module("importlib").unwrap();
    assert_eq!(importlib.native_provider, None);
    assert_eq!(importlib.source, "marker = 42\n");
}

#[test]
fn native_importlib_fallback_beats_namespace_and_stub_and_cannot_gain_namespace_children() {
    let f = Fixture::new();
    f.write("project/importlib/child.py", "value = 1\n");
    let entry = f.entry("from importlib import import_module\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert_eq!(
        graph.module("importlib").unwrap().native_provider,
        Some(compat_imports::NativeProvider::Importlib)
    );
    f.entry("import importlib.child\n");
    assert!(
        compat_imports::load_project(&entry, None)
            .unwrap()
            .pending_imports
            .values()
            .any(|error| error.message.contains("native importlib child module"))
    );
    fs::remove_file(f.0.join("project/importlib/child.py")).unwrap();
    fs::remove_dir(f.0.join("project/importlib")).unwrap();
    f.write(
        "project/importlib.pyi",
        "def import_module(name: str): ...\n",
    );
    f.entry("import importlib\n");
    assert_eq!(
        compat_imports::load_project(&entry, None)
            .unwrap()
            .module("importlib")
            .unwrap()
            .native_provider,
        Some(compat_imports::NativeProvider::Importlib)
    );
}

#[test]
fn pinned_stdlib_importlib_is_verified_before_native_adaptation_and_retains_child_scope() {
    let f = Fixture::new();
    let _ = f.inventory(
        &[
            ("importlib/__init__.py", "# pinned stdlib fixture\n"),
            ("importlib/child.py", "value = 1\n"),
        ],
        serde_json::json!([]),
    );
    let inventory_path = f.0.join("inventory.json");
    let mut data: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&inventory_path).unwrap()).unwrap();
    for record in data["files"].as_array_mut().unwrap() {
        record["package"] = "cpython-stdlib".into();
    }
    data["packages"] = serde_json::json!([{"name":"cpython-stdlib","version":"3.14.8","source_tree_sha256":data["source_tree_sha256"],"provenance":{"origin":"selected-interpreter-installed-stdlib"}}]);
    fs::write(&inventory_path, data.to_string()).unwrap();
    let inventory = SourceInventory::load(&inventory_path).unwrap();
    let entry = f.entry("import importlib.child\n");
    let graph = compat_imports::load_project(&entry, Some(&inventory)).unwrap();
    let module = graph.module("importlib").unwrap();
    assert_eq!(
        module.native_provider,
        Some(compat_imports::NativeProvider::Importlib)
    );
    assert_eq!(module.source_sha256, sha256(b"# pinned stdlib fixture\n"));
    assert_eq!(module.search_paths.len(), 1);
    assert_eq!(
        graph.module("importlib.child").unwrap().source,
        "value = 1\n"
    );
    f.write("external/importlib/__init__.py", "# modified after pin\n");
    assert!(
        compat_imports::load_project(&entry, Some(&inventory))
            .unwrap()
            .pending_imports
            .values()
            .any(|error| error.message.contains("source SHA256 mismatch"))
    );
}

#[test]
fn unavailable_imports_in_dead_branches_and_uncalled_scopes_are_recorded_not_executed() {
    let f = Fixture::new();
    let entry = f.entry("if False:\n    import absent_platform_module\ndef uncalled():\n    from absent_extension import value\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert_eq!(graph.modules.len(), 1);
    assert!(graph.module("absent_platform_module").is_none());
    assert!(graph.module("absent_extension").is_none());
    assert_eq!(
        graph.pending_imports["absent_platform_module"].kind,
        compat_imports::ImportFailureKind::Missing
    );
    assert_eq!(
        graph.pending_imports["absent_extension"].kind,
        compat_imports::ImportFailureKind::Missing
    );
    let sites = &graph.modules[graph.entry].imports;
    assert_eq!(sites.len(), 2);
    assert!(sites.iter().all(|site| !site.pending.is_empty()));
    let ImportKind::Import(aliases) = &sites[0].kind else {
        panic!()
    };
    assert_eq!(aliases[0].target, None);
    assert_eq!(aliases[0].bound_module, None);
    let ImportKind::From { base, .. } = &sites[1].kind else {
        panic!()
    };
    assert_eq!(*base, None);
}
#[test]
fn actual_annotationlib_adapter_is_selected_only_after_project_source_priority() {
    let fixture = Fixture::new();
    let entry = fixture.entry("from annotationlib import Format, ForwardRef\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    let module = graph.module("annotationlib").unwrap();
    assert_eq!(
        module.native_provider,
        Some(compat_imports::NativeProvider::Annotationlib)
    );
    assert_eq!(module.origin, SourceOrigin::Native);
    fixture.write("project/annotationlib.py", "custom_value=7\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    let module = graph.module("annotationlib").unwrap();
    assert_eq!(module.native_provider, None);
    assert_eq!(module.origin, SourceOrigin::Project);
    assert_eq!(module.source, "custom_value=7\n");
}
#[test]
fn native_types_adapter_preserves_project_shadowing_and_requires_pinned_source_hashes() {
    let fixture = Fixture::new();
    let entry = fixture.entry("from types import GenericAlias\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert_eq!(
        graph.module("types").unwrap().native_provider,
        Some(compat_imports::NativeProvider::Types)
    );
    fixture.write("project/types.py", "project_value=7\n");
    let graph = compat_imports::load_project(&entry, None).unwrap();
    assert_eq!(graph.module("types").unwrap().native_provider, None);
    assert_eq!(graph.module("types").unwrap().origin, SourceOrigin::Project);
    let pinned = Fixture::new();
    let _ = pinned.inventory(
        &[("types.py", "# pinned types fixture\n")],
        serde_json::json!([]),
    );
    let path = pinned.0.join("inventory.json");
    let mut data: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    for file in data["files"].as_array_mut().unwrap() {
        file["package"] = "cpython-stdlib".into();
    }
    data["packages"] = serde_json::json!([{"name":"cpython-stdlib","version":"3.14.8","source_tree_sha256":data["source_tree_sha256"],"provenance":{"origin":"selected-interpreter-installed-stdlib"}}]);
    fs::write(&path, data.to_string()).unwrap();
    let inventory = SourceInventory::load(&path).unwrap();
    let entry = pinned.entry("import types\n");
    let graph = compat_imports::load_project(&entry, Some(&inventory)).unwrap();
    let module = graph.module("types").unwrap();
    assert_eq!(
        module.native_provider,
        Some(compat_imports::NativeProvider::Types)
    );
    assert_eq!(module.source_sha256, sha256(b"# pinned types fixture\n"));
    pinned.write("external/types.py", "# modified after pin\n");
    let graph = compat_imports::load_project(&entry, Some(&inventory)).unwrap();
    assert!(
        graph
            .pending_imports
            .values()
            .any(|error| error.message.contains("source SHA256 mismatch"))
    );
}
