#![feature(rustc_private)]

use pyrustc::package_sources::{SourceInventory, sha256};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "pyrustc-package-sources-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("project")).unwrap();
        fs::create_dir_all(root.join("sources")).unwrap();
        Self(root)
    }
    fn write(&self, name: &str, body: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, body).unwrap();
        path
    }
    fn inventory(&self, files: &[(&str, &str)]) -> PathBuf {
        let mut records = Vec::new();
        let mut material = String::new();
        let mut files = files.to_vec();
        files.sort_by_key(|(name, _)| *name);
        for (name, body) in files {
            self.write(&format!("sources/{name}"), body);
            let digest = sha256(body.as_bytes());
            material.push_str(&format!("external/{name}\0{digest}\n"));
            records.push(serde_json::json!({"root_id":"external","relative_path":name,"sha256":digest,"kind":"python-source"}));
        }
        self.write("inventory.json", &serde_json::json!({"schema_version":1,"source_tree_sha256":sha256(material.as_bytes()),"roots":[{"id":"external","path":"sources"}],"files":records,"packages":[],"binary_extensions":[]}).to_string())
    }
    fn add_binary(&self, inventory: &PathBuf, name: &str, relative: &str) {
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(inventory).unwrap()).unwrap();
        // The extension is an inventory boundary, never loaded or executed.
        value["binary_extensions"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "path": format!("not-loaded-{name}.pyd"), "module_name": name,
                "root_id": "external", "relative_path": relative,
                "sha256": sha256(b"inventory only"), "kind": "binary-extension"
            }));
        fs::write(inventory, value.to_string()).unwrap();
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
                .starts_with("pyrustc-package-sources-")
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[test]
fn explicit_inventory_builds_external_python_sources_without_runtime_python() {
    let fixture = Fixture::new();
    let inventory = fixture.inventory(&[
        ("externalpkg/__init__.py", "from .maths import add\n"),
        (
            "externalpkg/maths.py",
            "def add(x: int, y: int) -> int:\n    return x + y\n",
        ),
    ]);
    SourceInventory::load(&inventory)
        .unwrap()
        .verify_sources()
        .unwrap();
    let input = fixture.write(
        "project/main.py",
        "from externalpkg import add\nprint(add(20, 22))\n",
    );
    for optimized in [false, true] {
        let executable = fixture
            .0
            .join(if cfg!(windows) { "app.exe" } else { "app" });
        let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        command
            .arg("build")
            .arg(&input)
            .arg("--package-sources")
            .arg(&inventory)
            .arg("-o")
            .arg(&executable);
        if optimized {
            command.arg("-O");
        }
        let built = command.output().unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let run = Command::new(&executable)
            .env("PATH", "")
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH")
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8(run.stdout).unwrap().trim(), "42");
    }
}

#[test]
fn changed_external_source_is_rejected_at_import() {
    let fixture = Fixture::new();
    let path = fixture.inventory(&[("dependency.py", "value: int = 1\n")]);
    let inventory = SourceInventory::load(&path).unwrap();
    fixture.write("sources/dependency.py", "value: int = 2\n");
    let input = fixture.write(
        "project/main.py",
        "import dependency\nprint(dependency.value)\n",
    );
    let errors = pyrustc::modules::load_project_with_sources(&input, inventory).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("source SHA256 mismatch")),
        "{errors:?}"
    );
}

#[test]
fn project_module_precedes_external_source_but_bare_stub_does_not_hide_implementation() {
    let fixture = Fixture::new();
    let inventory = fixture.inventory(&[("dependency.py", "value: int = 2\n")]);
    fixture.write("project/dependency.py", "value: int = 1\n");
    let input = fixture.write(
        "project/main.py",
        "import dependency\nprint(dependency.value)\n",
    );
    let loaded = pyrustc::modules::load_project_with_sources(
        &input,
        SourceInventory::load(&inventory).unwrap(),
    )
    .unwrap();
    assert!(
        loaded
            .modules
            .iter()
            .any(|module| module.name == "dependency" && module.source == "value: int = 1\n")
    );
    fs::remove_file(fixture.0.join("project/dependency.py")).unwrap();
    fixture.write("project/dependency.pyi", "value: int\n");
    let loaded = pyrustc::modules::load_project_with_sources(
        &input,
        SourceInventory::load(&inventory).unwrap(),
    )
    .unwrap();
    assert!(
        loaded
            .modules
            .iter()
            .any(|module| module.name == "dependency" && module.source == "value: int = 2\n")
    );
    // The legacy project-only entry point keeps its existing stub diagnostic.
    let errors = pyrustc::modules::load_project(&input).unwrap_err();
    assert!(
        errors.iter().any(|error| error
            .message
            .contains(".pyi interface but no .py implementation")),
        "{errors:?}"
    );
}

#[test]
fn project_regular_package_does_not_gain_external_namespace_children() {
    let fixture = Fixture::new();
    let inventory = fixture.inventory(&[("package/child.py", "value: int = 2\n")]);
    fixture.write("project/package/__init__.py", "");
    let input = fixture.write(
        "project/main.py",
        "import package.child\nprint(package.child.value)\n",
    );
    let errors = pyrustc::modules::load_project_with_sources(
        &input,
        SourceInventory::load(&inventory).unwrap(),
    )
    .unwrap_err();
    assert!(
        errors.iter().any(
            |error| error.message.contains("package.child") && error.message.contains("absent")
        ),
        "{errors:?}"
    );
}

#[test]
fn project_namespace_is_replaced_by_external_regular_package() {
    let fixture = Fixture::new();
    let inventory = fixture.inventory(&[
        ("package/__init__.py", ""),
        ("package/child.py", "value: int = 2\n"),
    ]);
    fixture.write("project/package/child.py", "value: int = 1\n");
    let input = fixture.write(
        "project/main.py",
        "import package.child\nprint(package.child.value)\n",
    );
    let loaded = pyrustc::modules::load_project_with_sources(
        &input,
        SourceInventory::load(&inventory).unwrap(),
    )
    .unwrap();
    assert!(
        loaded
            .modules
            .iter()
            .any(|module| module.name == "package.child" && module.source == "value: int = 2\n")
    );
}

#[test]
fn project_and_external_namespace_portions_combine() {
    let fixture = Fixture::new();
    let inventory = fixture.inventory(&[("package/remote.py", "value: int = 2\n")]);
    fixture.write("project/package/local.py", "value: int = 1\n");
    let input = fixture.write("project/main.py", "import package.local\nimport package.remote\nprint(package.local.value + package.remote.value)\n");
    let loaded = pyrustc::modules::load_project_with_sources(
        &input,
        SourceInventory::load(&inventory).unwrap(),
    )
    .unwrap();
    for (name, source) in [
        ("package.local", "value: int = 1\n"),
        ("package.remote", "value: int = 2\n"),
    ] {
        assert!(
            loaded
                .modules
                .iter()
                .any(|module| module.name == name && module.source == source)
        );
    }
}

#[test]
fn external_binary_supersedes_project_namespace_and_blocks_source_children() {
    let fixture = Fixture::new();
    let inventory = fixture.inventory(&[]);
    fixture.add_binary(&inventory, "package", "package.pyd");
    fixture.write("project/package/child.py", "value: int = 1\n");
    let input = fixture.write("project/main.py", "import package.child\n");
    let errors = pyrustc::modules::load_project_with_sources(
        &input,
        SourceInventory::load(&inventory).unwrap(),
    )
    .unwrap_err();
    assert!(
        errors.iter().any(|error| error
            .message
            .contains("module package requires a native binary adapter")),
        "{errors:?}"
    );
}

#[test]
fn project_regular_source_precedes_external_binary_and_excludes_its_children() {
    let fixture = Fixture::new();
    let inventory = fixture.inventory(&[]);
    fixture.add_binary(&inventory, "dependency", "dependency.pyd");
    fixture.add_binary(&inventory, "package.native", "package/native.pyd");
    fixture.write("project/dependency.py", "value: int = 1\n");
    fixture.write("project/package/__init__.py", "");
    let input = fixture.write(
        "project/main.py",
        "import dependency\nprint(dependency.value)\n",
    );
    let loaded = pyrustc::modules::load_project_with_sources(
        &input,
        SourceInventory::load(&inventory).unwrap(),
    )
    .unwrap();
    assert!(
        loaded
            .modules
            .iter()
            .any(|module| module.name == "dependency" && module.source == "value: int = 1\n")
    );
    fixture.write("project/main.py", "import package.native\n");
    let errors = pyrustc::modules::load_project_with_sources(
        &input,
        SourceInventory::load(&inventory).unwrap(),
    )
    .unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("package.native")
                && error.message.contains("absent")),
        "{errors:?}"
    );
    assert!(
        errors
            .iter()
            .all(|error| !error.message.contains("native binary adapter")),
        "{errors:?}"
    );
}

#[test]
fn explicit_inventory_uses_package_before_module_but_legacy_path_is_unchanged() {
    let fixture = Fixture::new();
    let inventory = fixture.inventory(&[]);
    fixture.write("project/dependency.py", "value: int = 1\n");
    fixture.write("project/dependency/__init__.py", "value: int = 2\n");
    let input = fixture.write(
        "project/main.py",
        "import dependency\nprint(dependency.value)\n",
    );
    let loaded = pyrustc::modules::load_project_with_sources(
        &input,
        SourceInventory::load(&inventory).unwrap(),
    )
    .unwrap();
    assert!(
        loaded
            .modules
            .iter()
            .any(|module| module.name == "dependency" && module.source == "value: int = 2\n")
    );
    let legacy = pyrustc::modules::load_project(&input).unwrap();
    assert!(
        legacy
            .modules
            .iter()
            .any(|module| module.name == "dependency" && module.source == "value: int = 1\n")
    );
}

#[test]
fn external_optional_native_name_keeps_stub_and_binary_boundary_diagnostics() {
    let fixture = Fixture::new();
    let inventory = fixture.inventory(&[]);
    fixture.write("sources/pyrust_sqlite.pyi", "def connect(path: str): ...\n");
    let input = fixture.write("project/main.py", "import pyrust_sqlite\n");
    let errors = pyrustc::modules::load_project_with_sources(
        &input,
        SourceInventory::load(&inventory).unwrap(),
    )
    .unwrap_err();
    assert!(
        errors.iter().any(|error| error
            .message
            .contains(".pyi interface but no .py implementation")),
        "{errors:?}"
    );
    fs::remove_file(fixture.0.join("sources/pyrust_sqlite.pyi")).unwrap();
    fixture.add_binary(&inventory, "pyrust_sqlite", "pyrust_sqlite.pyd");
    let errors = pyrustc::modules::load_project_with_sources(
        &input,
        SourceInventory::load(&inventory).unwrap(),
    )
    .unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("requires a native binary adapter")),
        "{errors:?}"
    );
}

#[test]
fn project_namespace_does_not_bypass_external_source_hash() {
    let fixture = Fixture::new();
    let inventory = fixture.inventory(&[("package/remote.py", "value: int = 2\n")]);
    fixture.write("project/package/local.py", "value: int = 1\n");
    let pinned = SourceInventory::load(&inventory).unwrap();
    fixture.write("sources/package/remote.py", "value: int = 99\n");
    let input = fixture.write("project/main.py", "import package.remote\n");
    let errors = pyrustc::modules::load_project_with_sources(&input, pinned).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("source SHA256 mismatch")),
        "{errors:?}"
    );
}

#[test]
fn deep_source_imports_report_original_location_on_a_small_stack() {
    let fixture = Fixture::new();
    let sources = (0..96)
        .map(|index| {
            (
                format!("chain_{index:02}.py"),
                if index == 95 {
                    "value: int = 1\n".to_owned()
                } else {
                    format!("# dependency {index}\nimport chain_{:02}\n", index + 1)
                },
            )
        })
        .collect::<Vec<_>>();
    let refs = sources
        .iter()
        .map(|(path, body)| (path.as_str(), body.as_str()))
        .collect::<Vec<_>>();
    let path = fixture.inventory(&refs);
    let input = fixture.write("project/main.py", "import chain_00\n");
    // A normal test worker can have a larger stack than the Windows CLI. This
    // specifically checks the recursive loader's supported minimum stack.
    let errors = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(move || {
            pyrustc::modules::load_project_with_sources(
                &input,
                SourceInventory::load(&path).unwrap(),
            )
            .unwrap_err()
        })
        .unwrap()
        .join()
        .unwrap();
    let diagnostic = errors
        .iter()
        .find(|error| error.message.contains("import depth limit"))
        .unwrap_or_else(|| panic!("{errors:?}"));
    assert_eq!((diagnostic.line, diagnostic.column), (2, 1));
    assert!(diagnostic.filename.ends_with("chain_30.py"));
    assert!(diagnostic.message.contains("main -> chain_00 -> chain_01"));
    assert!(diagnostic.message.contains("loading 'chain_31'"));
    assert_eq!(errors.len(), 1);
}

#[test]
fn ordinary_source_import_cycles_reuse_modules_without_consuming_depth() {
    let fixture = Fixture::new();
    let sources = (0..24)
        .map(|index| {
            (
                format!("cycle_{index:02}.py"),
                format!("import cycle_{:02}\n", (index + 1) % 24),
            )
        })
        .collect::<Vec<_>>();
    let refs = sources
        .iter()
        .map(|(path, body)| (path.as_str(), body.as_str()))
        .collect::<Vec<_>>();
    let path = fixture.inventory(&refs);
    let input = fixture.write("project/main.py", "import cycle_00\nimport cycle_12\n");
    let loaded =
        pyrustc::modules::load_project_with_sources(&input, SourceInventory::load(&path).unwrap())
            .unwrap();
    assert_eq!(loaded.modules.len(), 25);
    for index in 0..24 {
        assert_eq!(
            loaded
                .modules
                .iter()
                .filter(|module| module.name == format!("cycle_{index:02}"))
                .count(),
            1
        );
    }
}

#[test]
fn cli_deep_imports_exit_with_diagnostics_instead_of_stack_overflow() {
    let fixture = Fixture::new();
    let inventory = fixture.inventory(&[]);
    for index in 0..96 {
        fixture.write(
            &format!("project/chain_{index:02}.py"),
            if index == 95 {
                "pass\n".to_owned()
            } else {
                format!("# dependency\nimport chain_{:02}\n", index + 1)
            }
            .as_str(),
        );
    }
    let input = fixture.write("project/main.py", "import chain_00\n");
    // Both the legacy source path and the explicit inventory path share the
    // same guard; the subprocess verifies the actual platform CLI stack.
    for explicit in [false, true] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        command.arg("check").arg(&input);
        if explicit {
            command.arg("--package-sources").arg(&inventory);
        }
        let checked = command.output().unwrap();
        assert_eq!(checked.status.code(), Some(1), "{checked:?}");
        let error = String::from_utf8_lossy(&checked.stderr);
        assert!(error.contains("chain_30.py:2:1"), "{error}");
        assert!(error.contains("import depth limit"), "{error}");
        assert!(!error.contains("overflowed its stack"), "{error}");
    }
}

#[test]
fn fstrings_in_deep_dependencies_parse_without_sharing_the_import_stack() {
    let fixture = Fixture::new();
    let sources = (0..24)
        .map(|index| {
            (
                format!("formatted_{index:02}.py"),
                if index == 23 {
                    "message: str = f'answer {1 + 2}'\n".to_owned()
                } else {
                    format!(
                        "import formatted_{:02}\nmessage: str = f'answer {{1 + 2}}'\n",
                        index + 1
                    )
                },
            )
        })
        .collect::<Vec<_>>();
    let refs = sources
        .iter()
        .map(|(path, body)| (path.as_str(), body.as_str()))
        .collect::<Vec<_>>();
    let path = fixture.inventory(&refs);
    let input = fixture.write("project/main.py", "import formatted_00\n");
    let count = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(move || {
            pyrustc::modules::load_project_with_sources(
                &input,
                SourceInventory::load(&path).unwrap(),
            )
            .unwrap()
            .modules
            .len()
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(count, 25);
}
