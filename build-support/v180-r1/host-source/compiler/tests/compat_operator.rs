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
            "pyrustc-compat-operator-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("main.py");
        fs::write(&path, source).unwrap();
        // `_operator` is a real core builtin, ahead of project search paths. This
        // file must neither execute nor be parsed by the native source graph.
        fs::write(
            directory.join("_operator.py"),
            "this is not valid Python !!!\n",
        )
        .unwrap();
        Self {
            directory,
            source: path,
        }
    }
    fn with_original(source: &str) -> Self {
        let case = Self::new(source);
        fs::write(
            case.directory.join("operator.py"),
            include_bytes!("fixtures/original_operator314/operator.py"),
        )
        .unwrap();
        case
    }
    fn compare(&self, name: &str) {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/compat_operator-python314.json")).unwrap();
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
        if let Some(hash) = expected["module_sha256"].as_str() {
            let module = fs::read(self.directory.join("operator.py")).unwrap();
            assert_eq!(hash, pyrustc::package_sources::sha256(&module));
        }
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
                    .arg("-S")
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
            let hidden = self.directory.join("hidden-source.py");
            fs::rename(&self.source, &hidden).unwrap();
            let original = self.directory.join("operator.py");
            let hidden_original = self.directory.join("hidden-operator.py");
            if original.exists() {
                fs::rename(&original, &hidden_original).unwrap();
            }
            let output = deadline(
                Command::new(executable)
                    .env("PATH", "")
                    .env_remove("PYTHONHOME")
                    .env_remove("PYTHONPATH"),
            );
            fs::rename(&hidden, &self.source).unwrap();
            if hidden_original.exists() {
                fs::rename(&hidden_original, &original).unwrap();
            }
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
#[test]
fn native_operator_scalar_protocols_errors_and_identity_match_cpython314() {
    Case::new(include_str!("fixtures/compat_operator.py")).compare("native_api");
}

#[test]
fn original_cpython_operator_module_bootstraps_with_native_accelerator_and_python_factories() {
    Case::with_original(include_str!("fixtures/compat_operator_original.py"))
        .compare("original_module");
}
