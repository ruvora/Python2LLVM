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
            "pyrustc-native-exception-groups-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "fixtures/compat_exception_groups-python314.json"
        ))
        .unwrap();
        let case = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        for (relative, digest) in case["sources_sha256"].as_object().unwrap() {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/compat_exception_groups")
                .join(name)
                .join(relative);
            let bytes = fs::read(path).unwrap();
            let source = String::from_utf8(bytes.clone())
                .unwrap()
                .replace("\r\n", "\n");
            assert_eq!(
                pyrustc::package_sources::sha256(source.as_bytes()),
                digest.as_str().unwrap()
            );
            let path = project.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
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
        fs::rename(self.root.join("project"), self.root.join("hidden-sources")).unwrap();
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
impl Drop for Project {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let Ok(path) = self.root.canonicalize() else {
            return;
        };
        let Ok(parent) = std::env::temp_dir().canonicalize() else {
            return;
        };
        if path.parent() == Some(parent.as_path())
            && path.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .starts_with("pyrustc-native-exception-groups-")
            })
        {
            let _ = fs::remove_dir_all(path);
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
            panic!("native exception group regression exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn actual_group_constructors_tree_methods_and_members_match_python() {
    Project::new("constructors").compare();
}
#[test]
fn static_except_star_merge_context_aliases_and_actual_frame_tracebacks_match_python() {
    Project::new("static_handlers").compare();
}
#[test]
fn suspended_try_body_keeps_context_finally_and_asgi_shaped_handlers() {
    Project::new("suspended_body").compare();
}
#[test]
fn suspended_star_handlers_and_selectors_have_explicit_capability_boundaries() {
    for (source, diagnostic) in [
        (
            "async def f():\n try:\n  await body()\n except* ValueError:\n  await handler()\n",
            "suspension inside an except* handler",
        ),
        (
            "async def f():\n try:\n  await body()\n except* (await selector()):\n  pass\n",
            "suspension in an except* selector",
        ),
        (
            "def f():\n try:\n  yield 1\n except* ValueError:\n  yield 2\n",
            "suspension inside an except* handler",
        ),
    ] {
        let error = pyrustc::compat_codegen::parse(source, "star_suspension.py").unwrap_err();
        assert!(error.contains(diagnostic), "{error}");
    }
}
#[test]
fn star_control_rejects_only_exits_that_cross_the_handler_boundary() {
    for source in [
        "def f():\n try:pass\n except* ValueError:return 1\n",
        "for x in []:\n try:pass\n except* ValueError:break\n",
        "for x in []:\n try:pass\n except* ValueError:continue\n",
    ] {
        let error = pyrustc::compat_codegen::parse(source, "star_control.py").unwrap_err();
        assert!(error.contains("except*"), "{error}");
    }
    pyrustc::compat_codegen::parse("def f():\n try:pass\n except* ValueError:\n  for x in []:\n   break\n  def inner():\n   return 1\n", "star_control.py").unwrap();
}
