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
            "pyrustc-native-walrus-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/compat_walrus-python314.json")).unwrap();
        let case = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        for (relative, digest) in case["sources_sha256"].as_object().unwrap() {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/compat_walrus")
                .join(name)
                .join(relative);
            let source = fs::read_to_string(path).unwrap().replace("\r\n", "\n");
            assert_eq!(
                pyrustc::package_sources::sha256(source.as_bytes()),
                digest.as_str().unwrap()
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
            && path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("pyrustc-native-walrus-"))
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
            panic!("native walrus regression exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn eager_comprehension_walrus_preserves_enclosing_bindings_order_and_restoration() {
    Project::new("eager").compare();
}
#[test]
fn generator_walrus_preserves_lazy_writes_shared_cells_and_nested_scopes() {
    Project::new("generators").compare();
}
#[test]
fn invalid_walrus_bindings_keep_source_diagnostics_even_in_unexecuted_scopes() {
    let cases = [
        (
            "[(i:=0) for i in []]",
            "cannot rebind comprehension iteration variable 'i'",
        ),
        (
            "[[(i:=0)for j in []]for i in []]",
            "cannot rebind comprehension iteration variable 'i'",
        ),
        (
            "[(later:=0)for first in [] for later in []]",
            "cannot rebind comprehension iteration variable 'later'",
        ),
        (
            "class C:\n    result=[(bound:=item)for item in []]\n",
            "cannot be used in a class body",
        ),
        (
            "class C:\n    gen=((bound:=item)for item in [])\n",
            "cannot be used in a class body",
        ),
        (
            "class C:\n    global bound\n    result=[(bound:=item)for item in []]\n",
            "cannot be used in a class body",
        ),
        (
            "[i for i in (lambda: (bound:=[]))()]",
            "cannot be used in a comprehension iterable expression",
        ),
        (
            "(i for i in (lambda: (bound:=[]))())",
            "cannot be used in a comprehension iterable expression",
        ),
        (
            "class C[T]((Base:=object)):\n    pass\n",
            "named expression cannot be used within an annotation",
        ),
        (
            "class C:\n    def f[__T,_C__T](self):return __T\n",
            "duplicate type parameter '_C__T'",
        ),
        (
            "class C:\n    type A[__T,_C__T]=tuple[__T,_C__T]\n",
            "duplicate type parameter '_C__T'",
        ),
    ];
    for (source, expected) in cases {
        let error = pyrustc::compat_codegen::parse(source, "walrus_scope.py").unwrap_err();
        assert!(
            error.contains("walrus_scope.py:") && error.contains(expected),
            "{source}\n{error}"
        );
    }
}
