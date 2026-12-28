#![feature(rustc_private)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct NativeCase {
    directory: PathBuf,
    input: PathBuf,
}

impl NativeCase {
    fn new(source: &str) -> Self {
        let directory = loop {
            let next = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let directory =
                std::env::temp_dir().join(format!("pyrustc e2e {} {next}", std::process::id()));
            match fs::create_dir(&directory) {
                Ok(()) => break directory,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create {}: {error}", directory.display()),
            }
        };
        let input = directory.join("input.py");
        fs::write(&input, source).expect("write Python input");
        Self { directory, input }
    }

    fn cli(&self, command: &str) -> Command {
        let mut process = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        process
            .current_dir(&self.directory)
            .arg(command)
            .arg(&self.input);
        process
    }

    fn build(&self, optimized: bool) -> PathBuf {
        let output = self.directory.join(if optimized {
            "program optimized.exe"
        } else {
            "program debug.exe"
        });
        let mut command = self.cli("build");
        command.arg("-o").arg(&output);
        if optimized {
            command.arg("-O");
        }
        let result = command.output().expect("start compiler");
        assert_success(&result, &self.input);
        assert!(output.is_file(), "missing {}", output.display());
        for entry in fs::read_dir(&self.directory).expect("inspect compiler output") {
            let path = entry.expect("inspect output entry").path();
            assert_ne!(
                path.extension().and_then(|extension| extension.to_str()),
                Some("rs"),
                "unexpected intermediate Rust file {}",
                path.display()
            );
        }
        output
    }

    fn execute(&self, optimized: bool) -> Output {
        let executable = self.build(optimized);
        Command::new(executable)
            .current_dir(&self.directory)
            .env("PATH", "")
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH")
            .output()
            .expect("run generated native executable")
    }
}

impl Drop for NativeCase {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

fn output_text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec())
        .expect("process output is UTF-8")
        .replace("\r\n", "\n")
}

fn assert_success(output: &Output, input: &Path) {
    assert!(
        output.status.success(),
        "{} failed with {}\nstdout:\n{}\nstderr:\n{}",
        input.display(),
        output.status,
        output_text(&output.stdout),
        output_text(&output.stderr)
    );
}

fn assert_native_stdout(source: &str, expected: &str) {
    let case = NativeCase::new(source);
    let result = case.execute(false);
    assert_success(&result, &case.input);
    assert_eq!(output_text(&result.stdout), expected);
    assert!(
        result.stderr.is_empty(),
        "unexpected runtime diagnostic: {}",
        output_text(&result.stderr)
    );
}

#[test]
fn functions_recursion_and_loop_else_have_native_results() {
    assert_native_stdout(
        include_str!("fixtures/examples/e2e_control_flow.py"),
        "range complete\n720 7 6 1\n",
    );
}

#[test]
fn chained_comparisons_and_booleans_preserve_side_effect_order() {
    assert_native_stdout(
        include_str!("fixtures/examples/e2e_evaluation_order.py"),
        "3\n2\nFalse\n1\n2\n3\nTrue\nFalse\nTrue\nflag\nTrue\n",
    );
}

#[test]
fn shared_lists_survive_calls_and_mutation_during_iteration() {
    assert_native_stdout(
        include_str!("fixtures/examples/e2e_shared_list.py"),
        "[9, 2, 3, 4]\n[9, 2, 3, 4]\nTrue\n1\n2\n3\n",
    );
}

#[test]
fn unicode_indices_and_signed_numeric_edges_have_python_meaning() {
    assert_native_stdout(
        include_str!("fixtures/examples/e2e_unicode_numeric.py"),
        "4 🙂 ́\n-2 1 -2 -1\n-9223372036854775808\n0.125\n",
    );
}

#[test]
fn runtime_overflow_matches_in_debug_and_optimized_binaries() {
    let case =
        NativeCase::new("value: int = 9223372036854775807\nprint(\"before\")\nprint(value + 1)\n");
    let debug = case.execute(false);
    let optimized = case.execute(true);
    for result in [&debug, &optimized] {
        assert_eq!(result.status.code(), Some(1));
        assert_eq!(output_text(&result.stdout), "before\n");
        assert!(
            output_text(&result.stderr).contains("OverflowError"),
            "missing overflow diagnostic: {}",
            output_text(&result.stderr)
        );
    }
    assert_eq!(debug.stdout, optimized.stdout);
    assert_eq!(debug.stderr, optimized.stderr);
}

#[test]
fn division_by_zero_is_a_language_error() {
    let case = NativeCase::new("denominator: int = 0\nprint(5 // denominator)\n");
    let result = case.execute(false);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert!(
        output_text(&result.stderr).contains("ZeroDivisionError"),
        "unexpected diagnostic: {}",
        output_text(&result.stderr)
    );
}

#[test]
fn list_index_out_of_bounds_is_a_language_error() {
    let case = NativeCase::new("values: list[int] = [1]\nprint(values[1])\n");
    let result = case.execute(false);
    assert_eq!(result.status.code(), Some(1));
    assert!(
        output_text(&result.stderr).contains("IndexError"),
        "unexpected diagnostic: {}",
        output_text(&result.stderr)
    );
}

#[test]
fn type_errors_point_to_the_original_python_file() {
    let case = NativeCase::new("count: int = 1\ncount = \"wrong\"\n");
    let result = case.cli("check").output().expect("start compiler check");
    assert_eq!(result.status.code(), Some(1));
    let diagnostic = output_text(&result.stderr);
    assert!(
        diagnostic.contains(&format!("{}:2:", case.input.display())),
        "missing source location: {diagnostic}"
    );
    assert!(diagnostic.contains("expected int, found str"));
    assert!(!case.directory.join("input.exe").exists());
}

#[test]
fn declarations_are_required_before_assignment() {
    let case = NativeCase::new("count = 1\n");
    let result = case.cli("check").output().expect("start compiler check");
    assert_eq!(result.status.code(), Some(1));
    let diagnostic = output_text(&result.stderr);
    assert!(diagnostic.contains("requires a type annotation"));
    assert!(diagnostic.contains(&format!("{}:1:", case.input.display())));
}

#[test]
fn check_removes_metadata_and_run_propagates_native_output() {
    let case = NativeCase::new("print(7)\n");
    let metadata = case.directory.join("checked.rmeta");
    let checked = case
        .cli("check")
        .arg("-o")
        .arg(&metadata)
        .output()
        .expect("start compiler check");
    assert_success(&checked, &case.input);
    assert!(
        !metadata.exists(),
        "check should remove its temporary metadata"
    );

    let executed = case
        .cli("run")
        .arg("-o")
        .arg(case.directory.join("run.exe"))
        .output()
        .expect("start compiler run");
    assert_success(&executed, &case.input);
    assert_eq!(output_text(&executed.stdout), "7\n");
}

#[test]
fn inspect_emits_rustc_mir_for_python_functions() {
    let case = NativeCase::new(include_str!("fixtures/examples/choose_max.py"));
    let mir_path = case.directory.join("program.mir");
    let result = case
        .cli("inspect")
        .arg("--emit")
        .arg("mir")
        .arg("-o")
        .arg(&mir_path)
        .output()
        .expect("start MIR inspection");
    assert_success(&result, &case.input);
    let mir = fs::read_to_string(mir_path).expect("read generated MIR");
    assert!(mir.contains("choose_max("));
    assert!(mir.contains("switchInt"));
    assert!(mir.contains("return"));
}

#[test]
fn optimized_control_flow_preserves_result_and_output_order() {
    let case = NativeCase::new(include_str!("fixtures/examples/e2e_control_flow.py"));
    let debug = case.execute(false);
    let optimized = case.execute(true);
    assert_success(&debug, &case.input);
    assert_success(&optimized, &case.input);
    assert_eq!(debug.stdout, optimized.stdout);
    assert_eq!(debug.stderr, optimized.stderr);
    assert_eq!(
        output_text(&optimized.stdout),
        "range complete\n720 7 6 1\n"
    );
}

#[test]
fn augmented_list_assignment_evaluates_its_target_once() {
    assert_native_stdout(
        "def position() -> int:\n    print(\"index\")\n    return 0\n\nvalues: list[int] = [4]\nvalues[position()] += 3\nprint(values)\n",
        "index\n[7]\n",
    );
}

#[test]
fn keyword_arguments_preserve_source_order_and_defaults_share_values() {
    assert_native_stdout(
        include_str!("fixtures/examples/e2e_calls.py"),
        "10\n20\n2\n1\n102\n1020\n[1]\n[1, 2]\n3\n4\n3/4!\n",
    );
}

#[test]
fn builtin_conversions_reductions_and_methods_have_native_results() {
    assert_native_stdout(
        include_str!("fixtures/examples/e2e_builtins.py"),
        "[1, 2, 3, 4] 4 10 1 4\n1 3\n3 2 8 14\nHello 한|  HELLO 한  |  hello 한  \nTrue True\n['Hello', '한']\n2\n2 5\nNone 9 7\n0 0.0  False\n12 -3 2.5 1.0 None False 1\n[1, 'a']\n",
    );
}

#[test]
fn exception_constructors_and_isinstance_keep_the_error_kind() {
    assert_native_stdout(
        "error: Exception = ValueError(\"bad\")\nprint(isinstance(error, ValueError), isinstance(error, TypeError), isinstance(error, Exception))\nother: Exception = OSError(\"io\")\nprint(isinstance(other, OSError), isinstance(other, IOError))\n",
        "True False True\nTrue True\n",
    );
}

#[test]
fn empty_tuple_conversion_and_tuple_extension_use_declared_types() {
    assert_native_stdout(
        "values: list[int] = list(())\nvalues.extend((1, 2))\nprint(values)\nprint(sum((True, False)), max((\"a\", \"b\")))\n",
        "[1, 2]\n1 b\n",
    );
}

#[test]
fn callable_values_keep_identity_and_late_bound_shared_captures() {
    assert_native_stdout(
        include_str!("fixtures/examples/e2e_callable.py"),
        "7 9 True\n2 2 9\n11\n12\n",
    );
}

#[test]
fn closures_created_in_a_loop_share_the_late_bound_loop_cell() {
    assert_native_stdout(
        "from collections.abc import Callable\n\ndef make_readers() -> list[Callable[[], int]]:\n    readers: list[Callable[[], int]] = []\n    value: int\n    for value in range(3):\n        reader: Callable[[], int] = lambda: value\n        readers.append(reader)\n    return readers\n\nreaders: list[Callable[[], int]] = make_readers()\nprint(readers[0](), readers[1](), readers[2]())\n",
        "2 2 2\n",
    );
}

#[test]
fn a_function_must_be_defined_before_its_arguments_are_evaluated() {
    let case = NativeCase::new(
        "def argument() -> int:\n    print(\"argument evaluated\")\n    return 1\n\nlater(argument())\n\ndef later(value: int) -> int:\n    return value\n",
    );
    let result = case.execute(false);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert!(output_text(&result.stderr).contains("NameError"));
}

#[test]
fn input_flushes_its_prompt_and_preserves_a_final_line_without_newline() {
    let case = NativeCase::new(
        "first: str = input(\"name> \")\nprint(first)\nlast: str = input()\nprint(last)\n",
    );
    let mut child = Command::new(case.build(false))
        .current_dir(&case.directory)
        .env("PATH", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run program with standard input");
    child
        .stdin
        .take()
        .expect("open program standard input")
        .write_all(b"first\r\nlast")
        .expect("write input lines");
    let result = child
        .wait_with_output()
        .expect("collect native program output");
    assert_success(&result, &case.input);
    assert_eq!(output_text(&result.stdout), "name> first\nlast\n");
}

#[test]
fn input_reports_eof_after_writing_the_prompt() {
    let case = NativeCase::new("print(input(\"prompt> \"))\n");
    let result = case.execute(false);
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(output_text(&result.stdout), "prompt> ");
    assert!(output_text(&result.stderr).contains("EOFError"));
}

#[test]
fn typed_variadic_arguments_keyword_only_defaults_and_keyword_order() {
    let case = NativeCase::new(
        r#"
events: list[int] = []
def mark(value: int) -> int:
    events.append(value)
    return value
def combine(first: int, /, *values: int, scale: int = mark(5), **options: int) -> int:
    total: int = first
    value: int
    for value in values:
        total += value
    print(values, options, events)
    return total * scale
pair: tuple[int, int] = (2, 3)
print(combine(1, *pair, extra=mark(4), scale=mark(2), last=mark(6)))
print(combine(1, first=8))
"#,
    );
    for optimized in [false, true] {
        let result = case.execute(optimized);
        assert_success(&result, &case.input);
        assert_eq!(
            output_text(&result.stdout),
            "(2, 3) {'extra': 4, 'last': 6} [5, 4, 2, 6]\n12\n() {'first': 8} [5, 4, 2, 6]\n5\n"
        );
    }
}

#[test]
fn dynamic_tuple_slices_preserve_element_types_and_nested_aliases() {
    let case = NativeCase::new(
        r#"
shared: list[int] = [1]
values: tuple[list[int], str, int] = (shared, "text", 4)
start: int = 0
step: int = -1
part: tuple[int | str | list[int], ...] = values[start:3]
reversed_values: tuple[int | str | list[int], ...] = values[::step]
shared.append(2)
print(part, reversed_values, len(part), part[1])
try:
    step = 0
    print(values[::step])
except ValueError:
    print("zero step")
"#,
    );
    let result = case.execute(false);
    assert_success(&result, &case.input);
    assert_eq!(
        output_text(&result.stdout),
        "([1, 2], 'text', 4) (4, 'text', [1, 2]) 3 text\nzero step\n"
    );
}

#[test]
fn nan_keys_preserve_alias_identity_without_changing_numeric_equality() {
    let case = NativeCase::new(
        r#"
def identity(value: float) -> float:
    return value
nan: float = float("nan")
other: float = float("nan")
alias: float = identity(nan)
table: dict[float, int] = {}
table[nan] = 1
table[alias] = 2
table[other] = 3
table[nan + 0.0] = 4
table[-nan] = 5
keys: dict[tuple[float, int], str] = {(nan, 1): "found"}
print(len(table), table[nan], table[other], keys[(alias, 1)])
print(nan == nan, nan in [nan], [nan] == [alias], [nan] == [other])
"#,
    );
    for optimized in [false, true] {
        let result = case.execute(optimized);
        assert_success(&result, &case.input);
        assert_eq!(
            output_text(&result.stdout),
            "4 2 3 found\nFalse True True False\n"
        );
    }
}

#[test]
fn borrowed_string_reads_preserve_snapshots_across_capture_mutation_and_suspension() {
    let case = NativeCase::new(
        r#"
from typing import Generator
text: str = "old"
def change_global() -> str:
    global text
    text = "new"
    return "old"
print(text.startswith(change_global()), text)
def captured() -> None:
    text: str = "αbc"
    def change() -> int:
        nonlocal text
        text = "new"
        return 1
    print(text[change()], text)
def suspended() -> Generator[int | str, int, None]:
    text: str = "한🙂x"
    selected: str = text[(yield 1)]
    yield selected
values: Generator[int | str, int, None] = suspended()
print(next(values), values.send(1))
def ordinary() -> str:
    text: str = "  αbC0123  "
    text = text.strip().lower()
    return text[1:6]
captured()
print(ordinary())
"#,
    );
    for optimized in [false, true] {
        let result = case.execute(optimized);
        assert_success(&result, &case.input);
        assert_eq!(
            output_text(&result.stdout),
            "True new\n1 🙂\nb new\nbc012\n"
        );
        assert!(result.stderr.is_empty());
    }
}

#[test]
fn failed_repeated_definition_preserves_all_preceding_defaults_and_function_identity() {
    let case = NativeCase::new(
        r#"
from typing import Callable
state: int = 0
def first() -> int:
    return state
def second() -> int:
    if state == 1:
        raise ValueError("default failed")
    return 9
previous: Callable[[int, int], tuple[int, int]] | None = None
index: int
for index in range(2):
    try:
        def choose(left: int = first(), right: int = second()) -> tuple[int, int]:
            return (left, right)
    except ValueError:
        print("kept", choose is previous)
    previous = choose
    state += 1
    print(choose())
"#,
    );
    for optimized in [false, true] {
        let result = case.execute(optimized);
        assert_success(&result, &case.input);
        assert_eq!(output_text(&result.stdout), "(0, 9)\nkept True\n(0, 9)\n");
    }
}

#[test]
fn scalar_identity_restrictions_report_source_or_the_actual_union_variant() {
    let case = NativeCase::new("value: int = 1\nprint(value is value)\n");
    let output = case.cli("check").output().unwrap();
    assert!(!output.status.success());
    let error = output_text(&output.stderr);
    assert!(error.contains("input.py:2:"), "{error}");
    assert!(error.contains("explicit object representation"), "{error}");
    assert_native_stdout(
        "def same(value: int | str) -> bool:\n    return value is value\ntry:\n    print(same(1))\nexcept TypeError:\n    print('scalar identity requires an object')\n",
        "scalar identity requires an object\n",
    );
}

#[test]
fn container_indices_and_slice_bounds_can_suspend_without_holding_internal_borrows() {
    let case = NativeCase::new(
        r#"
from typing import Generator
def suspended() -> Generator[int | list[int] | tuple[int, ...], int, None]:
    values: list[int] = [10, 20, 30]
    fixed: tuple[int, int, int] = (10, 20, 30)
    selected: list[int] = values[(yield 1):]
    yield selected
    sliced: tuple[int, ...] = fixed[(yield 2):]
    yield sliced
    values[(yield 3)] = 99
    yield values
values: Generator[int | list[int] | tuple[int, ...], int, None] = suspended()
print(next(values), values.send(1))
print(next(values), values.send(1))
print(next(values), values.send(1))
"#,
    );
    for optimized in [false, true] {
        let result = case.execute(optimized);
        assert_success(&result, &case.input);
        assert_eq!(
            output_text(&result.stdout),
            "1 [20, 30]\n2 (20, 30)\n3 [10, 99, 30]\n"
        );
    }
}

#[test]
fn list_representation_analysis_preserves_live_iteration_and_escape_aliases() {
    let case = NativeCase::new(
        r#"
def local() -> int:
    values: list[int] = [1]
    value: int
    for value in values:
        if value < 3:
            values.append(value + 1)
    print(values)
    return len(values)
def escape() -> list[int]:
    shared: list[int] = [4]
    return shared
alias: list[int] = escape()
alias.append(5)
print(local(), alias)
"#,
    );
    let inspect = case.cli("inspect").output().unwrap();
    assert_success(&inspect, &case.input);
    let report = output_text(&inspect.stdout);
    assert!(report.contains("stack-owned lists"));
    let result = case.execute(true);
    assert_success(&result, &case.input);
    assert_eq!(output_text(&result.stdout), "[1, 2, 3]\n3 [4, 5]\n");
}

#[test]
fn dictionary_views_follow_changes_and_preserve_iterator_rules() {
    let case = NativeCase::new(
        r#"
from collections.abc import KeysView, ValuesView, ItemsView
data: dict[str, int] = {"a": 1}
values: ValuesView[int] = data.values()
keys: KeysView[str] = data.keys()
items: ItemsView[str, int] = data.items()
data["b"] = 2
data["a"] = 3
print(len(values), sum(values), "a" in keys, ("a", 3) in items)
print(keys == data.keys(), values == values, values == data.values())
key: str
value: int
for key, value in items:
    print(key, value)
try:
    for value in values:
        data["c"] = 4
except RuntimeError:
    print("changed")
print(values)
"#,
    );
    let result = case.execute(false);
    assert_success(&result, &case.input);
    assert_eq!(
        output_text(&result.stdout),
        "2 5 True True\nTrue True False\na 3\nb 2\nchanged\ndict_values([3, 2, 4])\n"
    );
}

#[test]
fn tuple_comparisons_membership_and_widening_preserve_values_and_identity() {
    let case = NativeCase::new(
        r#"
small: tuple[int, ...] = (1, 2)
widened: tuple[int | str, ...] = small
print(small is widened, small == (1, 2), (1, 2) < (1, 2, 3), [1, 2] < [1, 3])
print(2 in small, 2 in (1, "text", 2), 7 not in (), 3 in range(1, 6, 2))
print("a" < "b" < "c")
"#,
    );
    for optimized in [false, true] {
        let result = case.execute(optimized);
        assert_success(&result, &case.input);
        assert_eq!(
            output_text(&result.stdout),
            "True True True True\nTrue True True True\nTrue\n"
        );
    }
}
