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
            "pyrustc-compat-operations-{}-{}",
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
            serde_json::from_str(include_str!("fixtures/compat_operations-python314.json"))
                .unwrap();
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
            panic!("native operations regression exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
macro_rules! oracle {
    ($test:ident, $name:literal) => {
        #[test]
        fn $test() {
            Case::new(include_str!(concat!(
                "fixtures/compat_operations/",
                $name,
                ".py"
            )))
            .compare($name);
        }
    };
}
oracle!(
    numeric_comparison_index_slice_and_membership_match_python,
    "access"
);
oracle!(
    short_circuit_value_and_condition_contexts_match_python,
    "short_circuit"
);
oracle!(
    exact_string_specialization_preserves_dynamic_fallback,
    "exact_strings"
);
oracle!(
    while_else_nested_break_and_loop_definition_match_python,
    "while"
);
oracle!(for_iteration_break_continue_and_else_match_python, "for");
oracle!(
    source_intrinsics_preserve_rebinding_and_iterator_semantics,
    "source_intrinsics"
);
oracle!(
    fixed_unpacking_and_partial_assignment_match_python,
    "unpack"
);
oracle!(
    extended_arithmetic_and_reflected_slots_match_python,
    "arithmetic"
);
oracle!(
    augmented_assignment_order_alias_and_partial_failure_match_python,
    "augmented"
);
#[test]
fn loop_control_cannot_cross_a_function_or_class_boundary() {
    for source in [
        "break\n",
        "continue\n",
        "while True:\n    class Invalid:\n        break\n",
    ] {
        assert!(
            pyrustc::compat_codegen::parse(source, "control.py").is_err(),
            "{source}"
        );
    }
}
