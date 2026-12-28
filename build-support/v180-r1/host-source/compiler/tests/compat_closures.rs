#![feature(rustc_private)]
mod support_compat_reference;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

struct Case {
    directory: PathBuf,
    source: PathBuf,
    expected: String,
}
impl Case {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "pyrustc-closures-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let source = directory.join("main.py");
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/compat_closures-python314.json")).unwrap();
        let fixture = fixtures["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        let text = fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/compat_closures")
                .join(format!("{name}.py")),
        )
        .unwrap()
        .replace("\r\n", "\n");
        assert_eq!(
            fixture["source_sha256"],
            pyrustc::package_sources::sha256(text.as_bytes())
        );
        fs::write(&source, text).unwrap();
        Self {
            directory,
            source,
            expected: fixture["stdout"].as_str().unwrap().replace("\r\n", "\n"),
        }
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
            assert!(available);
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
        let mut executables = Vec::new();
        for optimize in [false, true] {
            let executable = self.directory.join(if cfg!(windows) {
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
            let built = deadline(&mut command);
            assert!(
                built.status.success(),
                "{}",
                String::from_utf8_lossy(&built.stderr)
            );
            executables.push(executable);
        }
        fs::rename(&self.source, self.directory.join("hidden-source.py")).unwrap();
        for executable in executables {
            let output = deadline(
                Command::new(executable)
                    .env("PATH", "")
                    .env_remove("PYTHONHOME")
                    .env_remove("PYTHONPATH"),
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
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}
fn deadline(command: &mut Command) -> Output {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(90);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= end {
            let _ = child.kill();
            panic!("native function attribute regression exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
macro_rules! oracle {
    ($test:ident,$name:literal) => {
        #[test]
        fn $test() {
            Case::new($name).compare();
        }
    };
}
oracle!(shared_cells_nonlocal_recursion_match_python, "shared");
oracle!(
    lambda_defaults_decorators_and_late_binding_match_python,
    "lambda"
);
oracle!(
    global_nonlocal_unbound_and_transitive_capture_match_python,
    "scopes"
);
oracle!(exception_target_clears_shared_cell_after_handler, "cleanup");
oracle!(
    frame_locals_proxy_and_code_metadata_use_actual_cells,
    "frames"
);
oracle!(
    private_names_and_nested_method_scopes_match_python,
    "private"
);
oracle!(
    class_cells_are_shared_and_filled_before_set_name,
    "class_cell"
);
oracle!(
    metaclass_classcell_validation_matches_python,
    "class_cell_errors"
);
oracle!(
    native_cell_type_constructor_comparison_hashing_and_finality_match_python,
    "cell_api"
);
oracle!(
    native_super_mro_descriptor_binding_and_method_wrappers_match_python,
    "super"
);
oracle!(
    native_super_frame_argument_and_cell_errors_match_python,
    "super_errors"
);
oracle!(
    keyword_and_with_auxiliary_nodes_preserve_closures_lambdas_and_code_names,
    "visitor_aux"
);
oracle!(
    source_name_errors_preserve_actual_identifier_metadata,
    "name_errors"
);

#[test]
fn invalid_scope_declarations_are_compile_time_diagnostics() {
    for (source, message) in [
        ("nonlocal missing\n", "nonlocal"),
        (
            "def f():\n    nonlocal missing\n",
            "no binding for nonlocal",
        ),
        ("def f(x):\n    global x\n", "parameter and global"),
        (
            "def f():\n    print(x)\n    global x\n",
            "used prior to global",
        ),
        (
            "def f():\n    x = 1\n    nonlocal x\n",
            "assigned to before nonlocal",
        ),
        (
            "def f():\n    global x\n    nonlocal x\n",
            "nonlocal and global",
        ),
    ] {
        let error = pyrustc::compat_codegen::parse(source, "scope.py").expect_err(source);
        assert!(error.contains(message), "{error}");
        assert!(error.contains("scope.py:"));
    }
}
