#![feature(rustc_private)]
use pyrustc::{frontend::analyze, stable_functions};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

#[test]
fn stable_definitions_require_a_closed_immutable_leading_prefix() {
    let source = "def contribution(value: int) -> int:\n    return value * 3\ndef checksum(count: int) -> int:\n    return contribution(count)\nprint(checksum(4))\n";
    let report = stable_functions::report(&analyze(source, "stable.py").unwrap());
    assert_eq!(
        report.into_iter().collect::<Vec<_>>(),
        vec!["checksum", "contribution"]
    );
    let source = "def first() -> int:\n    return later()\nprint(first())\ndef later() -> int:\n    return 4\n";
    let report = stable_functions::report(&analyze(source, "late.py").unwrap());
    assert!(report.contains("first") && !report.contains("later"));
    let source = "index: int\nfor index in range(2):\n    def value() -> int:\n        return index\n    print(value())\n";
    assert!(stable_functions::report(&analyze(source, "redefined.py").unwrap()).is_empty());
    let source = "def value(x: int = 1) -> int:\n    return x\nprint(value())\n";
    assert!(stable_functions::report(&analyze(source, "default.py").unwrap()).is_empty());
    let source = "def outer() -> int:\n    def nested() -> int:\n        return 3\n    return nested()\nprint(outer())\n";
    assert!(stable_functions::report(&analyze(source, "nested.py").unwrap()).is_empty());
    let source =
        "def value() -> int:\n    return 1\nclass Detailed(Exception):\n    pass\nprint(value())\n";
    assert!(stable_functions::report(&analyze(source, "exception.py").unwrap()).is_empty());
}

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Case(PathBuf);
impl Case {
    fn new(source: &str) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "pyrustc-optimizer-core-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("main.py"), source).unwrap();
        Self(directory)
    }
    fn check(&self, expected: &str, optimize: bool) {
        let executable = self.0.join(if optimize {
            "optimized.exe"
        } else {
            "debug.exe"
        });
        let mut compiler = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        compiler
            .arg("build")
            .arg(self.0.join("main.py"))
            .arg("-o")
            .arg(&executable);
        if optimize {
            compiler.arg("-O");
        }
        let compiled = compiler.output().unwrap();
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        let result = Command::new(executable).env("PATH", "").output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            String::from_utf8(result.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            expected
        );
        assert!(result.stderr.is_empty());
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[test]
fn definition_order_defaults_and_redefinitions_keep_their_errors_and_argument_order() {
    let case = Case::new(
        r#"
def forward() -> int:
    return missing(side())
def side() -> int:
    print("wrong side effect")
    return 1
try:
    forward()
except NameError:
    print("not defined")
def missing(value: int) -> int:
    return value
print(forward())
index: int
for index in range(2, 4):
    def current() -> int:
        return index
    print(current())
"#,
    );
    for optimize in [false, true] {
        case.check("not defined\nwrong side effect\n1\n2\n3\n", optimize);
    }
}

#[test]
fn string_staging_preserves_multiple_targets_and_setter_evaluation_order() {
    let case = Case::new(
        r#"
events: list[str] = []
class Holder:
    text: str = "old"
    @property
    def value(self) -> str:
        return self.text
    @value.setter
    def value(self, value: str) -> None:
        events.append("set")
        self.text = value
holder: Holder = Holder()
def make() -> str:
    events.append("rhs")
    return "  αBc  ".strip().lower()
def target() -> Holder:
    events.append("target")
    return holder
first: str = ""
second: str = ""
first = second = target().value = make()
print(first, second, holder.value, events)
"#,
    );
    for optimize in [false, true] {
        case.check("αbc αbc αbc ['rhs', 'target', 'set']\n", optimize);
    }
}

#[test]
fn specialized_range_keeps_negative_zero_and_extreme_step_semantics() {
    let case = Case::new(
        r#"
index: int
for index in range(-4):
    print("wrong")
for index in range(3):
    print(index)
for index in range(3, -2, -2):
    print(index)
for index in range(9223372036854775806, 9223372036854775807, 2):
    print(index)
try:
    range(0, 1, 0)
except ValueError:
    print("zero")
"#,
    );
    for optimize in [false, true] {
        case.check("0\n1\n2\n3\n1\n-1\n9223372036854775806\nzero\n", optimize);
    }
}
