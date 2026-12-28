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
            "pyrustc-generator-functions-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let source = directory.join("main.py");
        let fixtures: serde_json::Value = serde_json::from_str(include_str!(
            "fixtures/compat_generator_functions-python314.json"
        ))
        .unwrap();
        let fixture = fixtures["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        let text = fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/compat_generator_functions")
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

oracle!(
    generator_function_lifecycle_and_lazy_annotations_match_python,
    "lifecycle"
);
oracle!(
    generator_function_closures_methods_and_lambda_match_python,
    "scopes"
);
oracle!(
    async_generator_lifecycle_annotations_and_code_identity_match_python,
    "async_lifecycle"
);
oracle!(
    async_generator_await_closure_frame_and_value_identity_match_python,
    "async_await"
);
oracle!(
    async_for_real_suspension_loops_and_frames_match_python,
    "async_for"
);
oracle!(
    async_for_acquisition_drive_errors_and_causes_match_python,
    "async_for_errors"
);
oracle!(
    async_with_real_suspension_control_and_frames_match_python,
    "async_with"
);
oracle!(
    async_with_pending_exceptions_partial_enter_errors_and_close_match_python,
    "async_with_errors"
);

#[test]
fn async_generator_return_with_value_keeps_original_location() {
    for value in ["1", "None"] {
        let source = format!("async def values():\n    yield 1\n    return {value}\n");
        let error = pyrustc::compat_codegen::parse(&source, "async_return.py").unwrap_err();
        assert!(error.contains("async_return.py:3:5"), "{error}");
        assert!(
            error.contains("return") && error.contains("async generator"),
            "{error}"
        );
    }
}
