#![feature(rustc_private)]
mod support_compat_reference;
use pyrustc::compat_codegen;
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
            "pyrustc-compat-aot-{}-{}",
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
    fn compile(&self, optimize: bool, compat: bool) -> (PathBuf, Output) {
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
            .arg("-o")
            .arg(&executable);
        if compat {
            command.arg("--compat-native");
        }
        if optimize {
            command.arg("-O");
        }
        (executable, deadline(&mut command))
    }
    fn both_match_python(&self) {
        // The checked-in CPython oracle also runs on Python-free deployment builders.
        // A live reference, when available, must agree with that exact source fixture.
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/compat_codegen-python314.json")).unwrap();
        assert!(
            fixtures["reference_version"]
                .as_str()
                .unwrap()
                .starts_with("3.14.")
        );
        let source = fs::read_to_string(&self.source)
            .unwrap()
            .replace("\r\n", "\n");
        let fixture = fixtures["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["source"].as_str() == Some(source.as_str()))
            .expect("every native comparison needs an exact CPython source fixture");
        assert_eq!(
            fixture["source_sha256"].as_str().unwrap(),
            pyrustc::package_sources::sha256(source.as_bytes())
        );
        let expected = fixture["stdout"].as_str().unwrap().replace("\r\n", "\n");
        let explicit_reference = std::env::var_os("PYRUSTC_REFERENCE_PYTHON");
        let mut reference =
            Command::new(explicit_reference.as_deref().unwrap_or_else(|| {
                std::ffi::OsStr::new(if cfg!(windows) { "py" } else { "python3" })
            }));
        if cfg!(windows) && explicit_reference.is_none() {
            reference.arg("-3.14");
        }
        let available = support_compat_reference::available(&mut reference);
        if explicit_reference.is_some() {
            assert!(
                available,
                "PYRUSTC_REFERENCE_PYTHON must identify CPython 3.14"
            );
        }
        if available {
            let mut reference = Command::new(explicit_reference.as_deref().unwrap_or_else(|| {
                std::ffi::OsStr::new(if cfg!(windows) { "py" } else { "python3" })
            }));
            if cfg!(windows) && explicit_reference.is_none() {
                reference.arg("-3.14");
            }
            let output = deadline(reference.arg(&self.source).env("PYTHONIOENCODING", "utf-8"));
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
            let (executable, built) = self.compile(optimize, true);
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
            panic!("native compatibility regression exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn unannotated_function_is_actual_native_aot_and_strict_still_requires_types() {
    let case = Case::new("def add(x, y):\n    return x + y\nprint(add(20, 22))\n");
    let (_, strict) = case.compile(false, false);
    assert!(!strict.status.success());
    assert!(String::from_utf8_lossy(&strict.stderr).contains("type annotation"));
    case.both_match_python();
}

#[test]
fn defaults_keywords_aliases_local_shadowing_and_truthy_branches_match_python() {
    Case::new(
        r#"
output = print
def effect(value):
    output(value)
    return value
def add(x, y=effect(2), *, z=3):
    return x + y + z
alias = add
output(alias(z=effect(7), x=effect(1)))
def choose(value):
    if value:
        return add(1)
    else:
        return 0
output(choose(False), choose(True))
def invoke(print):
    return print(20, 22)
def pair(x, y):
    return x + y
output(invoke(pair))
print = pair
output(print(3, 4))
"#,
    )
    .both_match_python();
}

#[test]
fn dynamic_call_arity_and_variadic_collections_have_no_static_twelve_slot_limit() {
    let parameters = (0..24).map(|index| format!("a{index}")).collect::<Vec<_>>();
    let values = (0..24).map(|index| index.to_string()).collect::<Vec<_>>();
    let source = format!(
        "def many({}):\n    return {}\nprint(many({}))\ndef collect(x, /, y=2, *args, z=3, **kwargs):\n    return x, y, args, z, kwargs\nprint(collect(1, 4, 5, 6, z=7, label='ok'))\nprint(collect(1, x='keyword'))\n",
        parameters.join(", "),
        parameters.join(" + "),
        values.join(", ")
    );
    Case::new(&source).both_match_python();
}

#[test]
fn big_integers_binary_literals_and_float_formatting_match_python() {
    Case::new(
        r#"
def arithmetic(x, y):
    return (x + y) * 3 - 1
print(arithmetic(1267650600228229401496703205376, 1))
print(b'\x00\xff\x80', '한🙂', None, True)
print(1e-7, 1e20, 1e16, 1e15, 1e-4, -0.0)
print([1, 'two', b'\xff'], (True, None), {True: 'first', 1.0: 'last'})
"#,
    )
    .both_match_python();
}

#[test]
fn unsupported_syntax_is_rejected_even_in_an_unexecuted_branch_with_original_location() {
    let error = compat_codegen::parse("if False:\n    import os\n", "original.py").unwrap_err();
    assert!(
        error.contains("original.py:2:5") && error.contains("not supported"),
        "{error}"
    );
    for source in [
        "async def f():\n    yield 1\n    return 2\n",
        "class Example[T = int]:\n    pass\n",
        "items = [1]\nitems[0:1] += [2]\n",
        "match value:\n case [first, first]: pass\n",
        "def f(x):\n    return x\nf(x=1, x=2)\n",
        "def f(x=1, y):\n    return y\n",
        "def f(x, x):\n    return x\n",
    ] {
        assert!(
            compat_codegen::parse(source, "unsupported.py").is_err(),
            "{source}"
        );
    }
}

#[test]
fn uninitialized_function_local_keeps_runtime_unbound_local_error() {
    let case = Case::new("value = 7\ndef read():\n    print(value)\n    value = 8\nread()\n");
    for optimize in [false, true] {
        let (executable, built) = case.compile(optimize, true);
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let output = deadline(Command::new(executable).env("PATH", ""));
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("UnboundLocalError") && !error.contains("E0381"),
            "{error}"
        );
    }
}
