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
    files: Vec<PathBuf>,
}
impl Case {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "pyrustc-numeric-modules-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "fixtures/compat_numeric_modules-python314.json"
        ))
        .unwrap();
        let mut files = vec![];
        let main = directory.join("main.py");
        fs::write(&main, include_str!("fixtures/compat_numeric_modules.py")).unwrap();
        files.push(main);
        for (name, module) in fixture["modules"].as_object().unwrap() {
            let relative = std::path::Path::new(name);
            assert!(
                relative
                    .components()
                    .all(|component| matches!(component, std::path::Component::Normal(_)))
            );
            let path = directory.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let source = module["source"].as_str().unwrap();
            assert_eq!(
                module["sha256"],
                pyrustc::package_sources::sha256(source.as_bytes())
            );
            fs::write(&path, source).unwrap();
            files.push(path);
        }
        Self { directory, files }
    }
    fn compare(&self) {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "fixtures/compat_numeric_modules-python314.json"
        ))
        .unwrap();
        let source = fs::read_to_string(&self.files[0])
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(
            fixture["source_sha256"],
            pyrustc::package_sources::sha256(source.as_bytes())
        );
        let expected = fixture["stdout"].as_str().unwrap();
        let configured = std::env::var_os("PYRUSTC_REFERENCE_PYTHON");
        let reference = || {
            let mut command = Command::new(configured.as_deref().unwrap_or_else(|| {
                std::ffi::OsStr::new(if cfg!(windows) { "py" } else { "python3" })
            }));
            if cfg!(windows) && configured.is_none() {
                command.arg("-3.14");
            }
            command
        };
        let available = support_compat_reference::available(&mut reference());
        if configured.is_some() {
            assert!(available, "explicit CPython3.14 reference unavailable");
        }
        if available {
            let result = deadline(
                reference()
                    .arg("-S")
                    .arg(&self.files[0])
                    .env("PYTHONIOENCODING", "utf-8"),
            );
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(result.stderr.is_empty());
            assert_eq!(
                String::from_utf8(result.stdout)
                    .unwrap()
                    .replace("\r\n", "\n"),
                expected
            );
        }
        for optimized in [false, true] {
            let executable = self.directory.join(if cfg!(windows) {
                if optimized {
                    "optimized.exe"
                } else {
                    "debug.exe"
                }
            } else if optimized {
                "optimized"
            } else {
                "debug"
            });
            let mut build = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
            build
                .arg("build")
                .arg(&self.files[0])
                .arg("--compat-native")
                .arg("-o")
                .arg(&executable);
            for module in [
                "articles.migrations.0001_initial",
                "articles.migrations.0002_seed_article",
                "123",
            ] {
                build.arg("--include-module").arg(module);
            }
            if optimized {
                build.arg("-O");
            }
            let result = deadline(&mut build);
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let hidden = self.directory.join("hidden-sources");
            fs::create_dir_all(&hidden).unwrap();
            for (index, path) in self.files.iter().enumerate() {
                fs::rename(path, hidden.join(index.to_string())).unwrap();
            }
            let result = deadline(
                Command::new(&executable)
                    .env("PATH", "")
                    .env_remove("PYTHONHOME")
                    .env_remove("PYTHONPATH"),
            );
            for (index, path) in self.files.iter().enumerate() {
                fs::rename(hidden.join(index.to_string()), path).unwrap();
            }
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(result.stderr.is_empty());
            assert_eq!(
                String::from_utf8(result.stdout)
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
    let mut process = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        if process.try_wait().unwrap().is_some() {
            return process.wait_with_output().unwrap();
        }
        if Instant::now() >= until {
            let _ = process.kill();
            panic!("numeric module source test exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn configured_numeric_modules_match_cpython_importlib_without_runtime_sources() {
    Case::new().compare();
}
