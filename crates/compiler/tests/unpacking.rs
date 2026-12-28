#![feature(rustc_private)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct UnpackingCase {
    directory: PathBuf,
    source: PathBuf,
}

#[test]
fn dynamic_iterables_and_dictionary_keywords_bind_defaults_and_variadics() {
    UnpackingCase::new(r#"
def choose(first: int, /, second: str = "default", *rest: int, flag: bool = False, **options: int) -> None:
    print(first, second, rest, flag, options)

values: list[int | str] = [1, "value", 2, 3]
keywords: dict[str, bool | int] = {"flag": True, "extra": 9}
choose(*values, **keywords)
empty: list[int] = []
choose(4, *empty)
"#).assert_stdout("1 value (2, 3) True {'extra': 9}\n4 default () False {}\n");
}

#[test]
fn stars_expand_before_keyword_values_and_generators_expand_before_later_arguments() {
    UnpackingCase::new(
        r#"
from typing import Iterator

def value(label: str, result: int) -> int:
    print(label)
    return result

def values() -> Iterator[int]:
    print("yield one")
    yield 1
    print("yield two")
    yield 2

def target(first: int, second: int, third: int = 3) -> None:
    print(first, second, third)

target(third=value("keyword", 9), *values())
target(*values(), value("later positional", 8))
"#,
    )
    .assert_stdout(
        "yield one\nyield two\nkeyword\n1 2 9\nyield one\nyield two\nlater positional\n1 2 8\n",
    );
}

#[test]
fn invalid_dynamic_calls_raise_type_errors_after_argument_evaluation() {
    UnpackingCase::new(
        r#"
def target(first: int, *, named: int) -> None:
    print("wrong")

def keyword() -> dict[str, int]:
    print("evaluated keyword")
    return {"named": 3}

missing: list[int] = []
extra: list[int] = [1, 2]
wrong_type: list[str] = ["bad"]
try:
    target(*missing, **keyword())
except TypeError:
    print("missing")
try:
    target(*extra, **keyword())
except TypeError:
    print("extra")
try:
    target(*wrong_type, **keyword())
except TypeError:
    print("type")
"#,
    )
    .assert_stdout(
        "evaluated keyword\nmissing\nevaluated keyword\nextra\nevaluated keyword\ntype\n",
    );
}

#[test]
fn dynamic_keywords_reject_duplicates_unknown_names_and_non_string_keys() {
    UnpackingCase::new(
        r#"
def target(value: int) -> None:
    print("wrong")

values: list[int] = [1]
duplicate: dict[str, int] = {"value": 2}
unknown: dict[str, int] = {"other": 3}
invalid: dict[int, int] = {1: 4}
try:
    target(*values, **duplicate)
except TypeError:
    print("duplicate parameter")
try:
    target(**duplicate, **duplicate)
except TypeError:
    print("duplicate keyword")
try:
    target(**unknown)
except TypeError:
    print("unknown")
try:
    target(**invalid)
except TypeError:
    print("key")
"#,
    )
    .assert_stdout("duplicate parameter\nduplicate keyword\nunknown\nkey\n");
}

#[test]
fn zero_parameter_calls_still_validate_dynamic_packs() {
    UnpackingCase::new(
        r#"
def target() -> None:
    print("valid")

empty: list[int] = []
extra: list[int] = [1]
target(*empty)
try:
    target(*extra)
except TypeError:
    print("extra")
"#,
    )
    .assert_stdout("valid\nextra\n");
}

#[test]
fn constructors_and_bound_class_methods_share_the_dynamic_binder() {
    UnpackingCase::new(
        r#"
from typing import Self

class Box:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
    def add(self, *values: int, scale: int = 1, **options: int) -> int:
        return (self.value + sum(values) + options.get("bonus", 0)) * scale
    def zero(self) -> int:
        return self.value
    @classmethod
    def make(cls, value: int) -> Self:
        return cls(value)

values: list[int] = [3]
box: Box = Box(*values)
extra: list[int] = [4, 5]
keywords: dict[str, int] = {"scale": 2, "bonus": 6}
print(box.add(*extra, **keywords))
print(Box.make(*values).value)
empty: list[int] = []
print(box.zero(*empty))
try:
    box.zero(*values)
except TypeError:
    print("method extra")
"#,
    )
    .assert_stdout("36\n3\n3\nmethod extra\n");
}

#[test]
fn dynamic_stars_work_for_callable_values_and_empty_constructor_calls() {
    UnpackingCase::new(
        r#"
from typing import Callable

class Empty:
    pass

callback: Callable[[int, str], str] = lambda first, second: str(first) + second
values: list[int | str] = [4, "x"]
print(callback(*values))
empty: Empty = Empty(*[], **{})
print(isinstance(empty, Empty))
"#,
    )
    .assert_stdout("4x\nTrue\n");
}

#[test]
fn duplicate_dictionary_expansion_stops_before_evaluating_later_keyword_values() {
    UnpackingCase::new(
        r#"
def mapping(label: str) -> dict[str, int]:
    print(label)
    return {"value": 1}

def later() -> int:
    print("wrong")
    return 2

def target(**values: int) -> None:
    print("wrong call")

try:
    target(**mapping("first"), **mapping("second"), later=later())
except TypeError:
    print("duplicate")
"#,
    )
    .assert_stdout("first\nsecond\nduplicate\n");
}

#[test]
fn packed_unions_are_checked_per_value_against_narrower_parameter_unions() {
    UnpackingCase::new(
        r#"
def target(value: int | str) -> None:
    print(value)

first: list[int | str | float] = [4]
second: list[int | str | float] = ["value"]
third: list[int | str | float] = [1.5]
target(*first)
target(*second)
try:
    target(*third)
except TypeError:
    print("narrowing rejected")
"#,
    )
    .assert_stdout("4\nvalue\nnarrowing rejected\n");
}

impl UnpackingCase {
    fn new(program: &str) -> Self {
        let directory = loop {
            let id = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let candidate =
                std::env::temp_dir().join(format!("pyrustc unpacking {} {id}", std::process::id()));
            match fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create {}: {error}", candidate.display()),
            }
        };
        let source = directory.join("program.py");
        fs::write(&source, program).expect("write generator Python source");
        Self { directory, source }
    }

    fn compile(&self) -> PathBuf {
        let executable = self.directory.join("program.exe");
        let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        command
            .current_dir(&self.directory)
            .arg("build")
            .arg(&self.source)
            .arg("-o")
            .arg(&executable);
        let output = run_with_deadline(command);
        assert!(
            output.status.success(),
            "unpacking compilation failed for {}\n{}",
            self.source.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        executable
    }

    fn run(&self) -> Output {
        let mut command = Command::new(self.compile());
        command.current_dir(&self.directory).env("PATH", "");
        run_with_deadline(command)
    }

    fn assert_stdout(&self, expected: &str) {
        let output = self.run();
        assert!(
            output.status.success(),
            "unpacking program failed for {}\n{}",
            self.source.display(),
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

impl Drop for UnpackingCase {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

fn run_with_deadline(mut command: Command) -> Output {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start process");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if child.try_wait().expect("check process state").is_some() {
            return child.wait_with_output().expect("read process output");
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let output = child
                .wait_with_output()
                .expect("read timed-out process output");
            panic!(
                "unpacking process exceeded its deadline\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
