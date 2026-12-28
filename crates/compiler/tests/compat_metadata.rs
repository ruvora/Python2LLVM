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
            "pyrustc-native-metadata-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/compat_metadata-python314.json")).unwrap();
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
                .join("tests/fixtures/compat_metadata")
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
    source_module_spec_cycles_and_live_metadata_match_python,
    "spec"
);
native_case!(
    sys_and_importlib_native_cache_and_function_globals_match_python,
    "sys_importlib"
);
native_case!(
    deferred_imports_keep_dead_code_hooks_cache_and_error_taxonomy,
    "deferred"
);
native_case!(
    from_import_error_fields_use_actual_module_name_and_file,
    "import_payload"
);
native_case!(
    custom_import_hooks_never_start_uninitialized_children_and_star_does_not_use_cache,
    "hook_no_load"
);

#[test]
fn native_loader_and_process_metadata_describe_actual_native_execution() {
    let project = Project::new("spec");
    let child = fs::read(project.root.join("project/pkg/child.py")).unwrap();
    let digest = pyrustc::package_sources::sha256(&child);
    fs::write(&project.source,format!("import sys\nimport importlib\nimport pkg.child\nprint(sys.platform, sys.implementation.name)\nprint(type(pkg.child.__loader__).__name__, pkg.child.__spec__.cached is None)\nprint(pkg.child.__spec__._pyrustc_source_sha256 == '{digest}', pkg.child.__loader__.source_sha256 == '{digest}')\nprint(pkg.child.__spec__._pyrustc_source_origin, pkg.child.__loader__.source_origin)\nprint(importlib.__spec__.origin, importlib.__spec__.has_location)\n")).unwrap();
    let executables = [project.build(false), project.build(true)];
    fs::rename(
        project.root.join("project"),
        project.root.join("hidden-sources"),
    )
    .unwrap();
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
            format!(
                "package initializing True pkg\nchild initializing True pkg True\n{} pyrustc\nNativeAotLoader True\nTrue True\nproject project\npyrustc-native False\n",
                if cfg!(windows) { "win32" } else { "linux" }
            )
        );
    }
}
