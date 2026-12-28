#![feature(rustc_private)]
use pyrustc::{frontend::analyze, ownership};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

fn owned(source: &str, function: &str, variable: &str) -> bool {
    let p = analyze(source, "owned_maps.py").unwrap_or_else(|e| panic!("{e:?}"));
    ownership::owned_map_report(&p)
        .get(function)
        .is_some_and(|s| s.contains(variable))
}
#[test]
fn only_non_escaping_scalar_maps_select_private_storage() {
    let source = r#"
from collections.abc import ValuesView
from typing import Callable
def local() -> int:
    data: dict[int, int] = {}
    selected: set[int] = set()
    key: int
    value: int
    data[1] = 3
    selected.add(1)
    for key, value in data.items():
        if key in selected:
            return value
    return 0
def returned() -> dict[int, int]:
    data: dict[int, int] = {}
    return data
def aliased() -> int:
    data: dict[int, int] = {}
    other: dict[int, int] = data
    return len(other)
def view() -> ValuesView[int]:
    data: dict[int, int] = {}
    return data.values()
def identity() -> bool:
    data: dict[int, int] = {}
    return data is data
def captured() -> Callable[[], int]:
    data: dict[int, int] = {}
    return lambda: len(data)
def nested_payload() -> int:
    data: dict[int, list[int]] = {}
    return len(data)
async def suspended() -> int:
    data: dict[int, int] = {}
    return len(data)
"#;
    assert!(owned(source, "local", "data"));
    assert!(owned(source, "local", "selected"));
    for f in [
        "returned",
        "aliased",
        "view",
        "identity",
        "captured",
        "nested_payload",
        "suspended",
    ] {
        assert!(!owned(source, f, "data"), "{f}");
    }
}

#[test]
fn private_maps_preserve_order_membership_mutation_and_nan_aliases() {
    let source = r#"
def use() -> int:
    data: dict[str, int] = {"b": 2, "a": 1}
    data["b"] = 3
    data.pop("a")
    data["a"] = 4
    key: str
    value: int
    total: int = 0
    for key, value in data.items():
        print(key, value)
        data[key] = value + 1
        total += value
    print(data)
    selected: set[int] = set()
    selected.add(2)
    selected.add(1)
    selected.discard(2)
    selected.add(3)
    print(selected, len(selected), 1 in selected, 2 not in selected)
    item: int
    for item in selected:
        total += item
    infinite: float = float("inf")
    first: float = infinite - infinite
    second: float = infinite - infinite
    aliases: dict[float, int] = {}
    aliases[first] = 4
    aliases[second] = 7
    aliases[first] = 9
    nan_set: set[float] = set()
    nan_set.add(first)
    nan_set.add(second)
    nan_set.add(first)
    print(len(aliases), aliases[first], aliases[second], len(nan_set), first in nan_set)
    return total
print(use())
"#;
    for name in ["data", "selected", "aliases", "nan_set"] {
        assert!(owned(source, "use", name), "{name}");
    }
    Case::new(source).both("b 3\na 4\n{'b': 4, 'a': 5}\n{1, 3} 2 True True\n2 9 7 2 True\n11\n");
}

#[test]
fn structural_iteration_errors_and_escaped_views_keep_existing_behavior() {
    let source = r#"
from collections.abc import ValuesView
def dict_change() -> None:
    data: dict[int, int] = {1: 1}
    key: int
    value: int
    for key, value in data.items():
        data[2] = 2
def set_change() -> None:
    data: set[int] = {1}
    value: int
    for value in data:
        data.add(2)
def escaped() -> None:
    data: dict[str, int] = {"a": 1}
    view: ValuesView[int] = data.values()
    alias: dict[str, int] = data
    alias["b"] = 2
    print(data is alias, len(view), sum(view))
try:
    dict_change()
except RuntimeError:
    print("dict changed")
try:
    set_change()
except RuntimeError:
    print("set changed")
escaped()
"#;
    assert!(owned(source, "dict_change", "data"));
    assert!(owned(source, "set_change", "data"));
    assert!(!owned(source, "escaped", "data"));
    Case::new(source).both("dict changed\nset changed\nTrue 2 3\n");
}

#[test]
fn owned_list_repetition_preserves_operand_order_and_empty_negative_counts() {
    let source = r#"
events: list[str] = []
def item() -> int:
    events.append("item")
    return 1
def count() -> int:
    events.append("count")
    return 3
def use() -> None:
    left: list[int] = [item()] * count()
    right: list[int] = count() * [item()]
    negative: list[int] = [2] * -3
    empty: list[int] = [0] * 0
    left[1] = 9
    print(left, right, negative, empty)
use()
print(events)
"#;
    let program = analyze(source, "repeated.py").unwrap();
    for name in ["left", "right", "negative", "empty"] {
        assert!(ownership::report(&program)["use"].contains(name), "{name}");
    }
    Case::new(source).both("[1, 9, 1] [1, 1, 1] [] []\n['item', 'count', 'count', 'item']\n");
    let unsupported = analyze(
        "def use() -> None:\n    empty: list[int] = [] * 9223372036854775807\n",
        "empty_repeat.py",
    )
    .unwrap_err();
    assert!(unsupported.iter().any(|error| {
        error
            .message
            .contains("empty container requires an explicit element type context")
    }));
}

#[test]
fn integer_private_tables_keep_checked_key_types_extremes_and_order() {
    let source = r#"
def use() -> None:
    minimum: int = -9223372036854775807 - 1
    maximum: int = 9223372036854775807
    data: dict[int, int] = {minimum: 1, -1: 2, 0: 3, maximum: 4}
    data[int(True)] = 5
    data[1] = 6
    data[1099511627776] = 7
    data[-1099511627776] = 8
    print(data[minimum], data[maximum], data[int(True)], data[1], len(data))
    data.pop(minimum)
    data[minimum] = 9
    key: int
    value: int
    for key, value in data.items():
        print(key, value)
    selected: set[int] = {minimum, maximum, -1, 0, int(True), 1, 1099511627776}
    print(len(selected), int(True) in selected, 1 in selected, minimum in selected, maximum in selected)
    selected.discard(minimum)
    selected.add(minimum)
    print(selected)
    flags: dict[bool, int] = {True: 11, False: 13}
    print(flags[True], flags[False], len(flags))
    mixed: dict[int | float, int] = {}
    key_int: int | float = 1
    key_float: int | float = 1.0
    mixed[key_int] = 17
    mixed[key_float] = 19
    print(mixed[key_int], len(mixed))
use()
"#;
    for name in ["data", "selected", "flags"] {
        assert!(owned(source, "use", name), "{name}");
    }
    assert!(!owned(source, "use", "mixed"));
    Case::new(source).both(
        "1 4 6 6 7\n-1 2\n0 3\n9223372036854775807 4\n1 6\n1099511627776 7\n-1099511627776 8\n-9223372036854775808 9\n6 True True True True\n{9223372036854775807, -1, 0, 1, 1099511627776, -9223372036854775808}\n11 13 2\n19 1\n",
    );
    let errors = analyze(
        "def use() -> None:\n    data: dict[int, int] = {}\n    data[True] = 1\n",
        "bool_key.py",
    )
    .unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("expected int, found bool"))
    );
}

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Case {
    root: PathBuf,
    source: PathBuf,
}
impl Case {
    fn new(source: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pyrustc-owned-maps-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("main.py");
        fs::write(&path, source).unwrap();
        Self { root, source: path }
    }
    fn both(&self, expected: &str) {
        for optimize in [false, true] {
            let executable = self.root.join(if optimize {
                "optimized.exe"
            } else {
                "debug.exe"
            });
            let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
            command
                .arg("build")
                .arg(&self.source)
                .arg("-o")
                .arg(&executable);
            if optimize {
                command.arg("-O");
            }
            let built = command.output().unwrap();
            assert!(
                built.status.success(),
                "{}",
                String::from_utf8_lossy(&built.stderr)
            );
            let result = Command::new(executable).env("PATH", "").output().unwrap();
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
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
