#![feature(rustc_private)]

use pyrustc::{
    frontend::{Program, analyze},
    ownership,
};
use std::{
    collections::BTreeSet,
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

fn checked(source: &str) -> Program {
    analyze(source, "ownership.py").unwrap_or_else(|errors| {
        panic!(
            "{}",
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        )
    })
}
fn owns(program: &Program, function: &str, variable: &str) -> bool {
    ownership::report(program)
        .get(function)
        .is_some_and(|variables| variables.contains(variable))
}

#[test]
fn summaries_distinguish_reads_writes_and_retention() {
    let program = checked(
        r#"
from typing import Callable
saved: list[int] = []
def read(values: list[int]) -> int:
    return len(values) + values[0]
def write(values: list[int], value: int) -> None:
    values.append(value)
def both(values: list[int]) -> int:
    write(values, read(values))
    return read(values)
def returned(values: list[int]) -> list[int]:
    return values
def boxed(values: list[int]) -> list[list[int]]:
    return [values]
def stored(values: list[int]) -> None:
    global saved
    saved = values
def captured(values: list[int]) -> Callable[[], int]:
    return lambda: len(values)
def unknown(values: list[int], callback: Callable[[list[int]], int]) -> int:
    return callback(values)
"#,
    );
    let summaries = ownership::summaries(&program);
    let read = &summaries["read"].parameters["values"];
    assert!(read.read);
    assert!(!read.write);
    assert!(!read.escapes);
    let write = &summaries["write"].parameters["values"];
    assert!(write.write);
    assert!(!write.escapes);
    let both = &summaries["both"].parameters["values"];
    assert!(both.read && both.write);
    assert!(!both.escapes);
    for function in ["read", "write", "both"] {
        assert!(
            summaries[function].borrowed_parameters.contains("values"),
            "{function}"
        );
    }
    assert!(summaries["returned"].parameters["values"].returns);
    assert!(summaries["stored"].parameters["values"].stores);
    assert!(summaries["captured"].parameters["values"].captures);
    for function in ["returned", "boxed", "stored", "captured", "unknown"] {
        assert!(
            summaries[function].parameters["values"].escapes,
            "{function}"
        );
        assert!(
            !summaries[function].borrowed_parameters.contains("values"),
            "{function}"
        );
    }
}

#[test]
fn recursive_and_nested_effects_converge_and_keep_callers_owned() {
    let program = checked(
        r#"
def first(values: list[int], depth: int) -> int:
    if depth == 0:
        return len(values)
    values.append(depth)
    return second(values, depth - 1)
def second(values: list[int], depth: int) -> int:
    return first(values, depth)
def outer(values: list[int]) -> int:
    return second(values, 4)
def use() -> int:
    values: list[int] = []
    return outer(values)
"#,
    );
    let summaries = ownership::summaries(&program);
    for function in ["first", "second", "outer"] {
        let effects = &summaries[function].parameters["values"];
        assert!(effects.read && effects.write);
        assert!(!effects.escapes, "{function}: {effects:?}");
        assert!(summaries[function].borrowed_parameters.contains("values"));
    }
    assert!(owns(&program, "use", "values"));
}

#[test]
fn returns_globals_captures_and_suspended_functions_select_shared_storage() {
    let program = checked(
        r#"
from typing import Callable, Coroutine, Generator
saved: list[int] = []
def returned(values: list[int]) -> list[int]:
    return values
def stored(values: list[int]) -> None:
    global saved
    saved = values
def captured(values: list[int]) -> Callable[[], int]:
    return lambda: len(values)
async def delayed(values: list[int]) -> int:
    return len(values)
def generated(values: list[int]) -> Generator[int, None, None]:
    yield len(values)
def returning() -> list[int]:
    values: list[int] = [1]
    return returned(values)
def publishing() -> None:
    values: list[int] = [2]
    stored(values)
def capturing() -> Callable[[], int]:
    values: list[int] = [3]
    return captured(values)
def suspending() -> Coroutine[int]:
    values: list[int] = [4]
    return delayed(values)
def generating() -> Generator[int, None, None]:
    values: list[int] = [5]
    return generated(values)
"#,
    );
    for function in [
        "returning",
        "publishing",
        "capturing",
        "suspending",
        "generating",
    ] {
        assert!(!owns(&program, function, "values"), "{function}");
    }
    let summaries = ownership::summaries(&program);
    assert!(
        summaries
            .get("delayed")
            .is_none_or(|summary| summary.borrowed_parameters.is_empty())
    );
    assert!(
        summaries
            .get("generated")
            .is_none_or(|summary| summary.borrowed_parameters.is_empty())
    );
}

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Case {
    root: PathBuf,
    path: PathBuf,
}
impl Case {
    fn new(source: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pyrustc-ownership-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("main.py");
        fs::write(&path, source).unwrap();
        Self { root, path }
    }
    fn output(&self, optimized: bool) -> String {
        self.output_with_options(optimized, &[])
    }
    fn output_with_options(&self, optimized: bool, options: &[&str]) -> String {
        let exe = self.root.join(if optimized {
            "optimized.exe"
        } else {
            "debug.exe"
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        command.arg("build").arg(&self.path).arg("-o").arg(&exe);
        command.args(options);
        if optimized {
            command.arg("-O");
        }
        let built = command.output().unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let result = Command::new(exe)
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
        assert!(
            result.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout)
            .unwrap()
            .replace("\r\n", "\n")
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        if self.root.parent() == Some(std::env::temp_dir().as_path()) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn strict_ownership_cli_uses_locals_borrows_shared_aliases_and_list_transfers() {
    let case = Case::new(
        r#"
from typing import Annotated

def append_item(values: list[int]) -> int:
    values.append(9)
    return len(values)

def calculate() -> int:
    values: list[int] = [1, 2]
    weights: dict[int, int] = {1: 6}
    seen: set[int] = {1}
    if 1 in seen:
        return append_item(values) + weights[1]
    return 0

def count_values[T](values: list[T]) -> int:
    return len(values)

def shared_size() -> int:
    values: Annotated[list[int], "pyrustc:shared"] = [4]
    alias: Annotated[list[int], "pyrustc:shared"] = values
    alias.append(5)
    return count_values(values)

def make() -> Annotated[list[int], "pyrustc:transfer"]:
    result: list[int] = [1]
    result.append(7)
    return result

print(calculate(), shared_size(), make())
"#,
    );
    assert_eq!(
        case.output_with_options(false, &["--strict-ownership"]),
        "9 2 [1, 7]\n"
    );
    let mir = case.root.join("strict.mir");
    let output = Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("inspect")
        .arg(&case.path)
        .args(["--strict-ownership", "--emit", "mir", "-o"])
        .arg(&mir)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let mir = fs::read_to_string(mir).unwrap();
    assert!(mir.contains("OwnedList") && mir.contains("::into_list"));
}

#[test]
fn strict_ownership_cli_rejects_an_implicit_alias_without_changing_normal_mode() {
    let case = Case::new(
        r#"
def length() -> int:
    values: list[int] = [1]
    alias: list[int] = values
    alias.append(2)
    return len(values)

print(length())
"#,
    );
    let output = Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("check")
        .arg(&case.path)
        .arg("--strict-ownership")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("pyrustc:shared"), "{message}");
    assert_eq!(case.output(false), "2\n");
}

#[test]
fn borrowed_helpers_preserve_aliases_when_two_parameters_refer_to_one_list() {
    let source = r#"
def mutate(left: list[int], right: list[int]) -> int:
    left.append(2)
    right.append(left[0] + len(left))
    return len(right)
def use() -> int:
    values: list[int] = [1]
    length: int = mutate(values, values)
    print(values, length)
    return sum(values)
print(use())
"#;
    let program = checked(source);
    assert!(owns(&program, "use", "values"));
    assert_eq!(
        ownership::summaries(&program)["mutate"].borrowed_parameters,
        BTreeSet::from(["left".into(), "right".into()])
    );
    let case = Case::new(source);
    for optimized in [false, true] {
        assert_eq!(case.output(optimized), "[1, 2, 3] 3\n6\n");
    }
}

#[test]
fn borrowed_nested_recursion_and_live_iteration_observe_all_mutations() {
    let source = r#"
def leaf(values: list[int], remaining: int) -> int:
    if remaining == 0:
        return len(values)
    values.append(remaining)
    return middle(values, remaining - 1)
def middle(values: list[int], remaining: int) -> int:
    return leaf(values, remaining)
def extend(values: list[int]) -> None:
    value: int
    for value in values:
        if value < 3:
            values.append(value + 1)
def use() -> int:
    recursive: list[int] = []
    length: int = middle(recursive, 3)
    growing: list[int] = [1]
    extend(growing)
    print(recursive, growing, length)
    return sum(recursive) + sum(growing)
print(use())
"#;
    let program = checked(source);
    for variable in ["recursive", "growing"] {
        assert!(owns(&program, "use", variable));
    }
    let case = Case::new(source);
    for optimized in [false, true] {
        assert_eq!(case.output(optimized), "[3, 2, 1] [1, 2, 3] 3\n12\n");
    }
}

#[test]
fn escaping_helpers_return_share_and_capture_the_original_list() {
    let source = r#"
from typing import Callable
shared: list[int] = []
def alias(values: list[int]) -> list[int]:
    return values
def box(values: list[int]) -> list[list[int]]:
    return [values]
def publish(values: list[int]) -> None:
    global shared
    shared = values
def capture(values: list[int]) -> Callable[[], int]:
    return lambda: len(values)
def return_alias() -> list[int]:
    values: list[int] = [1]
    result: list[int] = alias(values)
    result.append(2)
    print(values is result, values)
    return result
def store_alias() -> list[int]:
    values: list[int] = [3]
    publish(values)
    shared.append(4)
    print(values is shared, values)
    return values
def captured_alias() -> Callable[[], int]:
    values: list[int] = [5]
    operation: Callable[[], int] = capture(values)
    values.append(6)
    print(values, operation())
    return operation
def box_alias() -> list[int]:
    values: list[int] = [9]
    holder: list[list[int]] = box(values)
    holder[0].append(10)
    print(values is holder[0], values)
    return values
returned: list[int] = return_alias()
stored: list[int] = store_alias()
operation: Callable[[], int] = captured_alias()
boxed: list[int] = box_alias()
returned.append(7)
stored.append(8)
print(returned, shared, operation())
"#;
    let program = checked(source);
    for function in ["return_alias", "store_alias", "captured_alias", "box_alias"] {
        assert!(!owns(&program, function, "values"));
    }
    let case = Case::new(source);
    for optimized in [false, true] {
        assert_eq!(
            case.output(optimized),
            "True [1, 2]\nTrue [3, 4]\n[5, 6] 2\nTrue [9, 10]\n[1, 2, 7] [3, 4, 8] 2\n"
        );
    }
}

#[test]
fn owned_helper_calls_preserve_definition_checks_before_arguments() {
    let source = r#"
events: list[int] = []
def mark() -> int:
    events.append(1)
    return 7
def use() -> int:
    values: list[int] = []
    helper(values, mark())
    return len(values)
try:
    print(use())
except NameError:
    print(events)
def helper(values: list[int], value: int) -> None:
    values.append(value)
print(use(), events)
"#;
    assert!(owns(&checked(source), "use", "values"));
    let case = Case::new(source);
    for optimized in [false, true] {
        assert_eq!(case.output(optimized), "[]\n1 [1]\n");
    }
}

#[test]
fn mixed_owned_and_shared_arguments_keep_their_distinct_storage_and_aliases() {
    let source = r#"
shared: list[int] = [10]
def combine(local: list[int], outside: list[int]) -> int:
    local.append(outside[0])
    outside.append(local[0])
    return len(local) + len(outside)
def use() -> int:
    private: list[int] = [1]
    result: int = combine(private, shared)
    print(private, shared)
    return result
print(use(), shared)
"#;
    assert!(owns(&checked(source), "use", "private"));
    let case = Case::new(source);
    for optimized in [false, true] {
        assert_eq!(case.output(optimized), "[1, 10] [10, 1]\n4 [10, 1]\n");
    }
}

#[test]
fn single_iterable_reductions_are_reads_but_multiple_list_operands_return_aliases() {
    let program = checked(
        r#"
def minimum(values: list[int]) -> int:
    return min(values)
def maximum(values: list[int]) -> int:
    return max(values)
def choose(left: list[int], right: list[int]) -> list[int]:
    return min(left, right)
def reducing() -> int:
    values: list[int] = [1, 2]
    return minimum(values) + maximum(values)
def choosing() -> list[int]:
    left: list[int] = [1]
    right: list[int] = [2]
    return choose(left, right)
"#,
    );
    let summaries = ownership::summaries(&program);
    for name in ["minimum", "maximum"] {
        let effect = &summaries[name].parameters["values"];
        assert!(effect.read && !effect.escapes);
        assert!(summaries[name].borrowed_parameters.contains("values"));
    }
    for parameter in ["left", "right"] {
        assert!(summaries["choose"].parameters[parameter].escapes);
        assert!(!summaries["choose"].borrowed_parameters.contains(parameter));
        assert!(!owns(&program, "choosing", parameter));
    }
    assert!(owns(&program, "reducing", "values"));
}

#[test]
fn list_count_and_index_observe_nan_alias_identity_in_debug_and_optimized_code() {
    let case = Case::new(
        r#"
infinite: float = float("inf")
first: float = infinite - infinite
second: float = infinite - infinite
alias: float = first
values: list[float] = [first]
print(values.count(first), values.count(second), values.count(alias))
print(values.index(first))
try:
    print(values.index(second))
except ValueError:
    print("distinct")
seen: list[int] = []
class Item:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value
    def __eq__(self, other: Item) -> bool:
        seen.append(self.value)
        return self.value == other.value
items: list[Item] = [Item(1), Item(2), Item(1)]
print(items.count(Item(1)), items.index(Item(2)))
try:
    print(items.index(Item(9)))
except ValueError:
    print("missing")
print(len(seen))
before: int = len(seen)
print(items.count(items[0]), len(seen) - before)
"#,
    );
    for optimized in [false, true] {
        assert_eq!(
            case.output(optimized),
            "1 0 1\n0\ndistinct\n2 1\nmissing\n8\n2 2\n"
        );
    }
}
