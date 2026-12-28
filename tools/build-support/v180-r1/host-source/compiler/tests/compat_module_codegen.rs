#![feature(rustc_private)]
mod support_compat_reference;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

struct Project {
    root: PathBuf,
    source: PathBuf,
    expected: String,
}
impl Project {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "pyrustc-native-modules-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/compat_modules-python314.json")).unwrap();
        assert!(
            fixture["reference_version"]
                .as_str()
                .unwrap()
                .starts_with("3.14.")
        );
        let case = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        for (relative, digest) in case["sources_sha256"].as_object().unwrap() {
            let original = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/compat_modules")
                .join(name)
                .join(relative);
            let source = fs::read_to_string(original).unwrap().replace("\r\n", "\n");
            assert_eq!(
                digest.as_str().unwrap(),
                pyrustc::package_sources::sha256(source.as_bytes())
            );
            let path = project.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, source).unwrap();
        }
        Self {
            source: project.join("main.py"),
            root,
            expected: case["stdout"].as_str().unwrap().replace("\r\n", "\n"),
        }
    }
    fn build(&self, optimize: bool) -> PathBuf {
        let executable = self.root.join(if cfg!(windows) {
            if optimize {
                "optimized.exe"
            } else {
                "debug.exe"
            }
        } else if optimize {
            "optimized"
        } else {
            "debug"
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        command
            .arg("build")
            .arg(&self.source)
            .arg("--compat-native")
            .arg("-o")
            .arg(&executable);
        if optimize {
            command.arg("-O");
        }
        let output = deadline(&mut command);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        executable
    }
    fn compare(&self) {
        let explicit = std::env::var_os("PYRUSTC_REFERENCE_PYTHON");
        let reference = || {
            let mut command = Command::new(explicit.as_deref().unwrap_or_else(|| {
                std::ffi::OsStr::new(if cfg!(windows) { "py" } else { "python3" })
            }));
            if cfg!(windows) && explicit.is_none() {
                command.arg("-3.14");
            }
            command
        };
        let available = support_compat_reference::available(&mut reference());
        if explicit.is_some() {
            assert!(available, "explicit reference Python is unavailable");
        }
        if available {
            let output = deadline(
                reference()
                    .arg("-B")
                    .arg(&self.source)
                    .env("PYTHONIOENCODING", "utf-8"),
            );
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.stderr.is_empty());
            assert_eq!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .replace("\r\n", "\n"),
                self.expected
            );
        }
        let executables = [self.build(false), self.build(true)];
        // Both native programs execute after every original source path vanishes.
        // No Python executable or source loader can satisfy this assertion.
        fs::rename(self.root.join("project"), self.root.join("hidden-sources")).unwrap();
        for executable in executables {
            let output = isolated(executable);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.stderr.is_empty());
            assert_eq!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .replace("\r\n", "\n"),
                self.expected
            );
        }
        assert!(!self.root.read_dir().unwrap().any(|entry| {
            entry
                .unwrap()
                .path()
                .extension()
                .is_some_and(|extension| extension == "rs")
        }));
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
fn isolated(executable: PathBuf) -> Output {
    deadline(
        Command::new(executable)
            .env("PATH", "")
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH"),
    )
}
fn deadline(command: &mut Command) -> Output {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= until {
            let _ = child.kill();
            panic!("native module regression exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
macro_rules! native_case {
    ($test:ident,$name:literal) => {
        #[test]
        fn $test() {
            Project::new($name).compare();
        }
    };
}
native_case!(
    packages_keep_module_globals_metadata_and_canonical_builtin_identity,
    "packages"
);
native_case!(cycles_observe_partial_modules_and_initialize_once, "cycles");
native_case!(
    from_import_and_dotted_alias_respect_current_parent_attributes,
    "attribute_first"
);
native_case!(
    function_and_class_imports_bind_in_their_original_scopes,
    "local_scopes"
);
native_case!(
    star_import_and_namespace_metadata_match_python,
    "star_namespace"
);
native_case!(
    builtin_dictionary_capture_and_mutation_match_python,
    "builtin_snapshots"
);
native_case!(
    canonical_builtin_module_dict_and_source_precedence_match_python,
    "builtin_module"
);
native_case!(
    import_hook_receives_original_scope_arguments_and_ignores_global_shadow,
    "import_hook_scopes"
);
native_case!(
    import_hook_return_controls_dotted_alias_and_from_binding,
    "import_hook_return"
);
native_case!(
    relative_import_hook_observes_original_name_level_and_fromlist,
    "relative_hook"
);
native_case!(
    module_dict_is_the_live_global_storage_in_functions_and_attributes,
    "module_dict"
);
native_case!(
    module_getattr_fromlist_and_star_side_effects_match_python,
    "module_getattr"
);
native_case!(
    native_import_builtin_supports_absolute_relative_and_keyword_calls,
    "import_builtin_kwargs"
);

#[test]
fn configured_modules_are_linked_without_eager_imports() {
    let project = Project::new("packages");
    let source_root = project.source.parent().unwrap();
    let package = source_root.join("configured");
    fs::create_dir(&package).unwrap();
    fs::write(package.join("__init__.py"), "print('configured')\n").unwrap();
    fs::write(package.join("settings.py"), "print('settings')\nanswer = 42\n").unwrap();
    fs::write(
        &project.source,
        "import sys\nprint('configured' in sys.modules)\nname = 'configured.' + 'settings'\nsettings = __import__(name, fromlist=('answer',))\nprint(settings.answer)\n",
    ).unwrap();

    let executable = project.root.join(if cfg!(windows) { "settings.exe" } else { "settings" });
    let mut compiler = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
    let built = deadline(compiler
        .arg("build")
        .arg(&project.source)
        .args(["--compat-native", "--include-module", "configured.settings", "-o"])
        .arg(&executable));
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));

    let hidden = project.root.join("hidden-project");
    fs::rename(source_root, &hidden).unwrap();
    let output = isolated(executable);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8(output.stdout).unwrap().replace("\r\n", "\n"), "False\nconfigured\nsettings\n42\n");
}

#[test]
fn import_bindings_are_function_locals_before_the_import_executes() {
    let project = Project::new("local_scopes");
    fs::write(
        &project.source,
        "dependency = 1\ndef read():\n    print(dependency)\n    import dependency\nread()\n",
    )
    .unwrap();
    for optimize in [false, true] {
        let output = isolated(project.build(optimize));
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("UnboundLocalError") && !error.contains("E0381"),
            "{error}"
        );
    }
}
#[test]
fn unsupported_imported_source_keeps_its_original_filename_and_offset() {
    let project = Project::new("packages");
    fs::write(
        project.root.join("project/pkg/child.py"),
        "def values():\n    match value:\n        case 1j:\n            pass\n",
    )
    .unwrap();
    let error = pyrustc::compat_codegen::parse_project(&project.source, None).unwrap_err();
    assert!(
        error.contains("child.py:3:14") && error.contains("not supported"),
        "{error}"
    );
}
#[test]
fn star_imports_are_rejected_in_function_and_class_scope() {
    for source in [
        "def read():\n    from dependency import *\n",
        "class C:\n    from dependency import *\n",
    ] {
        let project = Project::new("local_scopes");
        fs::write(&project.source, source).unwrap();
        let error = pyrustc::compat_codegen::parse_project(&project.source, None).unwrap_err();
        assert!(
            error.contains("star imports are only allowed at module scope"),
            "{error}"
        );
    }
}
