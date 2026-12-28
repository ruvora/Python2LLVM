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
            "pyrustc-annotations-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let source = directory.join("main.py");
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/compat_annotations-python314.json"))
                .unwrap();
        let fixture = fixtures["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        let text = fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/compat_annotations")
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
    annotations_run_lazily_after_defaults_and_before_cache,
    "lazy"
);
oracle!(
    annotation_closures_are_separate_and_hidden_format_is_unshadowed,
    "closure"
);
oracle!(
    annotation_setters_and_result_validation_match_python,
    "setters"
);
oracle!(
    annotation_failure_retry_formats_and_source_lines_match_python,
    "failures"
);
oracle!(
    local_annotations_are_ignored_and_targets_keep_side_effect_order,
    "locals"
);
oracle!(
    method_annotations_keep_live_class_dict_and_managed_slots,
    "methods"
);
#[test]
fn ignored_local_annotations_still_enforce_annotation_syntax_and_scope_rules() {
    for (source, message) in [
        ("def f():\n x:(y:=1)\n", "named expression"),
        ("def f():\n x:(yield 1)\n", "yield expression"),
        ("def f():\n global x\n x:int\n", "annotated name"),
    ] {
        let error = pyrustc::compat_codegen::parse(source, "annotations.py").unwrap_err();
        assert!(error.contains(message), "{error}");
    }
    for source in [
        "def f():\n x:tuple[int,...]\n",
        "def f():\n x:(lambda:(yield 1))\n",
    ] {
        pyrustc::compat_codegen::parse(source, "annotations.py").unwrap();
    }
}
