#![feature(rustc_private)]
mod support_compat_reference;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

struct Project {
    root: PathBuf,
    source: PathBuf,
}
impl Project {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "pyrustc-rust-module-layout-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        for (name, source) in [
            (
                "left.py",
                "VALUE=5\nevents=['left']\nclass A:\n def value(self): return VALUE\ndef read(): return VALUE\ndef factory(x):\n def result(y): return x+y\n return result\ndef values():\n yield VALUE\n import right\n yield right.VALUE\nimport right\nevents.append('left done')\n",
            ),
            (
                "right.py",
                "import left\nVALUE=7\nleft.events.append('right')\nclass B(left.A):\n def value(self): return super().value()+VALUE\nasync def pending(value):\n return 1+await value\n",
            ),
            (
                "main.py",
                "import left\nimport right\nimport sys\nfrom types import FunctionType\nprint(left.events,right.left is left,right.B().value(),left.factory(3)(4),list(left.values()))\ncopy=FunctionType(left.read.__code__,{'VALUE':11})\nprint(left.read(),copy(),copy.__code__ is left.read.__code__,left.read.__code__.co_filename==left.__file__)\nclass Pause:\n def __await__(self):\n  yield 'pending'\n  return 8\nc=right.pending(Pause())\nprint(c.send(None))\ntry:\n c.send(None)\nexcept StopIteration as done:\n print(done.value,c.cr_frame is None)\n",
            ),
        ] {
            fs::write(project.join(name), source).unwrap();
        }
        Self {
            source: project.join("main.py"),
            root,
        }
    }
    fn build(&self, name: &str, batch: &str, layout: &str, optimize: bool, check: bool) -> PathBuf {
        let output = self.root.join(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_owned()
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        command
            .arg(if check { "check" } else { "build" })
            .arg(&self.source)
            .arg("--compat-native")
            .env("PYRUSTC_COMPAT_BATCH_SIZE", batch)
            .env("PYRUSTC_COMPAT_RUST_MODULES", layout)
            .env_remove("PYRUSTC_TRACE_PHASES");
        if !check {
            command.arg("-o").arg(&output);
        }
        if optimize {
            command.arg("-O");
        }
        let result = deadline(&mut command);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        output
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            fs::remove_dir_all(&self.root).unwrap();
        }
    }
}
fn deadline(command: &mut Command) -> Output {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(180);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= until {
            let _ = child.kill();
            panic!("native module batch test exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn rust_module_layouts_preserve_import_cycles_classes_closures_code_metadata_and_coroutines() {
    let project = Project::new();
    let expected =
        "['left', 'right', 'left done'] True 12 7 [5, 7]\n5 11 True True\npending\n9 True\n";
    let explicit = std::env::var_os("PYRUSTC_REFERENCE_PYTHON");
    let reference = || {
        let mut command =
            Command::new(explicit.as_deref().unwrap_or_else(|| {
                std::ffi::OsStr::new(if cfg!(windows) { "py" } else { "python3" })
            }));
        if cfg!(windows) && explicit.is_none() {
            command.arg("-3.14");
        }
        command
    };
    if support_compat_reference::available(&mut reference()) {
        let output = deadline(reference().arg("-B").arg(&project.source));
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            expected
        );
    } else {
        assert!(explicit.is_none(), "explicit reference Python unavailable");
    }
    project.build("flat-metadata", "1", "0", false, true);
    project.build("module-metadata", "1", "1", false, true);
    let executables = [
        project.build("flat-debug", "1", "0", false, false),
        project.build("module-debug", "1", "1", false, false),
        project.build("flat-optimized", "2", "0", true, false),
        project.build("module-optimized", "2", "1", true, false),
    ];
    fs::rename(
        project.root.join("project"),
        project.root.join("hidden-sources"),
    )
    .unwrap();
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
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            expected
        );
    }
}
