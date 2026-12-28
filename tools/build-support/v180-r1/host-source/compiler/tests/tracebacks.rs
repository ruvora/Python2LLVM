#![feature(rustc_private)]

use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Case {
    directory: PathBuf,
}
impl Case {
    fn new(files: &[(&str, &str)]) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "pyrustc-traceback-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        for (filename, source) in files {
            fs::write(directory.join(filename), source).unwrap();
        }
        Self { directory }
    }
    fn failure(&self, optimize: bool) -> String {
        let executable = self.directory.join(if optimize {
            "optimized.exe"
        } else {
            "debug.exe"
        });
        let mut compiler = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        compiler
            .arg("build")
            .arg(self.directory.join("main.py"))
            .arg("-o")
            .arg(&executable);
        if optimize {
            compiler.arg("-O");
        }
        let built = compiler.output().unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let output = Command::new(executable).env("PATH", "").output().unwrap();
        assert!(!output.status.success());
        String::from_utf8(output.stderr)
            .unwrap()
            .replace("\r\n", "\n")
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        if !std::thread::panicking()
            && self.directory.parent() == Some(std::env::temp_dir().as_path())
        {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

#[test]
fn arithmetic_error_reports_original_modules_and_call_chain() {
    let case = Case::new(&[
        ("main.py", "from helper import outer\nouter(0)\n"),
        (
            "helper.py",
            "def inner(value: int) -> int:\n    return 1 // value\ndef outer(value: int) -> int:\n    return inner(value)\n",
        ),
    ]);
    for optimize in [false, true] {
        let error = case.failure(optimize);
        assert!(error.contains("ZeroDivisionError"), "{error}");
        assert!(error.contains("main.py\", line 2, in <module>"), "{error}");
        assert!(error.contains("helper.py\", line 4, in outer"), "{error}");
        assert!(error.contains("helper.py\", line 2, in inner"), "{error}");
        assert_eq!(error.matches("  File ").count(), 3, "{error}");
    }
}

#[test]
fn explicit_raise_and_bare_reraise_keep_the_original_throw_site() {
    let case = Case::new(&[(
        "main.py",
        "def fail() -> None:\n    raise ValueError('bad')\ndef relay() -> None:\n    try:\n        fail()\n    except ValueError:\n        raise\nrelay()\n",
    )]);
    let error = case.failure(false);
    assert!(error.contains("line 2, in fail"), "{error}");
    assert!(error.contains("line 5, in relay"), "{error}");
    assert!(error.contains("line 8, in <module>"), "{error}");
    assert!(!error.contains("line 7, in relay"), "{error}");
    assert_eq!(error.matches("  File ").count(), 3, "{error}");
}

#[test]
fn generic_error_maps_to_definition_instead_of_synthetic_source() {
    let case = Case::new(&[(
        "main.py",
        "def fail[T](value: T, divisor: int) -> T:\n    print(1 // divisor)\n    return value\nfail[int](7, 0)\n",
    )]);
    let error = case.failure(true);
    assert!(error.contains("main.py\", line 2,"), "{error}");
    assert!(error.contains("in fail[int]"), "{error}");
    assert!(!error.contains("__specialized_"), "{error}");
    assert!(error.contains("main.py\", line 4, in <module>"), "{error}");
    assert_eq!(error.matches("  File ").count(), 2, "{error}");
}

#[test]
fn suspended_functions_keep_their_source_frame_on_resume() {
    for source in [
        "from typing import Generator\ndef fail() -> Generator[int, None, None]:\n    yield 1\n    print(1 // 0)\nvalue: Generator[int, None, None] = fail()\nnext(value)\nnext(value)\n",
        "from asyncio import run, sleep\nasync def fail() -> int:\n    await sleep(0.0)\n    return 1 // 0\nrun(fail())\n",
    ] {
        let case = Case::new(&[("main.py", source)]);
        let error = case.failure(true);
        assert!(error.contains("line 4, in fail"), "{error}");
        assert!(error.contains("in <module>"), "{error}");
        assert_eq!(error.matches("  File ").count(), 2, "{error}");
    }
}

#[test]
fn class_methods_and_returned_closures_report_their_python_owners() {
    let case = Case::new(&[(
        "main.py",
        "from typing import Callable\nclass Reader:\n    def fail(self) -> int:\n        return 1 // 0\ndef make(value: Reader) -> Callable[[], int]:\n    def read() -> int:\n        return value.fail()\n    return read\nread: Callable[[], int] = make(Reader())\nread()\n",
    )]);
    let error = case.failure(true);
    assert!(error.contains("line 4, in Reader.fail"), "{error}");
    assert!(error.contains("line 7, in make.read"), "{error}");
    assert!(error.contains("line 10, in <module>"), "{error}");
    assert_eq!(error.matches("  File ").count(), 3, "{error}");
}
