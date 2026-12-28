#![feature(rustc_private)]
use std::{
    fs,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn run(source: &str, optimize: bool) -> String {
    let directory = std::env::temp_dir().join(format!(
        "pyrustc-generics-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&directory).unwrap();
    let input = directory.join("main.py");
    let binary = directory.join("app.exe");
    fs::write(&input, source).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
    command.arg("build").arg(&input).arg("-o").arg(&binary);
    if optimize {
        command.arg("-O");
    }
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result = Command::new(&binary)
        .env("PATH", "")
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let stdout = String::from_utf8(result.stdout)
        .unwrap()
        .replace("\r\n", "\n");
    fs::remove_dir_all(directory).unwrap();
    stdout
}

#[test]
fn function_and_container_specializations_have_distinct_checked_bodies() {
    let source = r#"
def identity[T](value: T) -> T:
    return value
def first[T](values: list[T]) -> T:
    return values[0]
words: list[str] = ["first", "second"]
numbers: list[int] = [41, 2]
print(identity(1) + first(numbers), identity[str]("hello") + first(words))
"#;
    for optimized in [false, true] {
        assert_eq!(run(source, optimized), "42 hellofirst\n");
    }
}

#[test]
fn recursive_generic_and_generic_class_preserve_shared_fields() {
    let source = r#"
def find[T](values: list[T], index: int) -> T:
    if index == 0:
        return values[0]
    return find(values, index - 1)
class Box[T]:
    def __init__(self, values: list[T]) -> None:
        self.values: list[T] = values
    def first(self) -> T:
        return find(self.values, 0)
numbers: list[int] = [7]
box: Box[int] = Box[int](numbers)
alias: Box[int] = box
numbers[0] = 9
word: Box[str] = Box[str](["shared"])
print(alias.first(), word.first(), alias is box)
"#;
    assert_eq!(run(source, false), "9 shared True\n");
}

#[test]
fn generic_defaults_are_evaluated_once_even_for_unused_templates() {
    let source = r#"
events: list[int] = []
def default() -> int:
    events.append(1)
    return 8
def choose[T](value: T, count: int = default()) -> T:
    return value
def unused[T](value: T, count: int = default()) -> T:
    return value
print(len(events), choose(4), choose("text"), len(events))
"#;
    assert_eq!(run(source, false), "2 4 text 2\n");
}

#[test]
fn generic_class_bodies_and_mutable_storage_belong_to_each_used_specialization() {
    let source = r#"
events: list[int] = []
def mark() -> list[int]:
    events.append(1)
    return []
class Box[T]:
    values: list[int] = mark()
class Unused[T]:
    values: list[int] = mark()
first: Box[int] = Box[int]()
second: Box[int] = Box[int]()
words: Box[str] = Box[str]()
first.values.append(7)
print(events, second.values, words.values, first.values is second.values)
"#;
    assert_eq!(run(source, false), "[1, 1] [7] [] True\n");
}

#[test]
fn bounded_types_and_template_diagnostics_keep_original_lines() {
    assert_eq!(
        run(
            "def twice[T: (int, str)](value: T) -> T:\n    return value + value\nprint(twice(3), twice(\"a\"))\n",
            false
        ),
        "6 aa\n"
    );
    let errors = pyrustc::frontend::analyze(
        "def bounded[T: int](value: T) -> T:\n    return value\nx: str = bounded(\"wrong\")\n",
        "bounds.py",
    )
    .unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.line == 3 && error.message.contains("bound")),
        "{errors:?}"
    );
    let errors = pyrustc::frontend::analyze(
        "def bad[T](value: T) -> int:\n    return value\nx: int = bad(\"wrong\")\n",
        "body.py",
    )
    .unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.line == 2 && error.message.contains("requires int")),
        "{errors:?}"
    );
}
