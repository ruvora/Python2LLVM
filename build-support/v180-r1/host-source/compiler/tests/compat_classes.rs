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
}
impl Case {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "pyrustc-compat-class-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("main.py");
        fs::write(&path, source).unwrap();
        Self {
            directory,
            source: path,
        }
    }
    fn compare(&self, name: &str) {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/compat_classes-python314.json")).unwrap();
        assert!(
            fixture["reference_version"]
                .as_str()
                .unwrap()
                .starts_with("3.14.")
        );
        let source = fs::read_to_string(&self.source)
            .unwrap()
            .replace("\r\n", "\n");
        let expected = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        assert_eq!(
            expected["source_sha256"],
            pyrustc::package_sources::sha256(source.as_bytes())
        );
        let expected = expected["stdout"].as_str().unwrap().replace("\r\n", "\n");
        let override_python = std::env::var_os("PYRUSTC_REFERENCE_PYTHON");
        let reference = || {
            let mut command = Command::new(override_python.as_deref().unwrap_or_else(|| {
                std::ffi::OsStr::new(if cfg!(windows) { "py" } else { "python3" })
            }));
            if cfg!(windows) && override_python.is_none() {
                command.arg("-3.14");
            }
            command
        };
        let available = support_compat_reference::available(&mut reference());
        if override_python.is_some() {
            assert!(available, "explicit reference Python is unavailable");
        }
        if available {
            let output = deadline(
                reference()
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
                expected
            );
        }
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
                expected
            );
        }
        assert!(!self.directory.read_dir().unwrap().any(|entry| {
            entry
                .unwrap()
                .path()
                .extension()
                .is_some_and(|extension| extension == "rs")
        }));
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
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= until {
            let _ = child.kill();
            panic!("native class regression exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
macro_rules! oracle {
    ($test:ident, $name:literal) => {
        #[test]
        fn $test() {
            Case::new(include_str!(concat!(
                "fixtures/compat_classes/",
                $name,
                ".py"
            )))
            .compare($name);
        }
    };
}
oracle!(
    methods_inheritance_and_class_namespaces_match_python,
    "bindings"
);
oracle!(
    decorators_and_defaults_keep_python_evaluation_order,
    "decorators"
);
oracle!(
    data_descriptors_and_set_name_run_through_native_callbacks,
    "descriptors"
);
oracle!(
    private_names_parameters_and_nested_qualnames_match_python,
    "private_names"
);
oracle!(
    attribute_assignment_and_conditional_definitions_keep_order,
    "assignment_order"
);

#[test]
fn unsupported_class_features_and_private_parameter_collisions_are_source_diagnostics() {
    for (source, expected) in [
        (
            "def outer():\n    class C:\n        nonlocal missing\n",
            "no binding for nonlocal",
        ),
        (
            "class C:\n    def f(self, __x, _C__x):\n        pass\n",
            "private-name mangling",
        ),
        ("class C[T = int]:\n    pass\n", "type-parameter defaults"),
        ("class C(*bases):\n    pass\n", "not supported"),
    ] {
        let error = pyrustc::compat_codegen::parse(source, "class_cells.py").unwrap_err();
        assert!(error.contains(expected), "{error}");
        assert!(!error.contains("E0381"));
    }
}
