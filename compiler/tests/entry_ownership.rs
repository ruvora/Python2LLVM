#![feature(rustc_private)]
use pyrustc::{entry_ownership, frontend::analyze};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

#[test]
fn only_unobserved_module_scalars_use_entry_storage() {
    let program = analyze("count: int = 5\ntotal: int = 0\nindex: int\nfor index in range(count):\n    total += index\nprint(total)\n", "entry.py").unwrap();
    let owned = entry_ownership::report(&program);
    assert!(
        owned.contains_key("count") && owned.contains_key("total") && owned.contains_key("index")
    );
    let program = analyze("from typing import Callable\nshared: int = 1\ncaptured: int = 2\nprivate: int = 3\ndef read() -> int:\n    return shared\nreader: Callable[[], int] = lambda: captured\nprint(private, read(), reader())\n", "entry.py").unwrap();
    let owned = entry_ownership::report(&program);
    assert!(!owned.contains_key("shared") && !owned.contains_key("captured"));
    assert!(owned.contains_key("private"));
}

#[test]
fn protected_entry_control_flow_keeps_the_existing_global_contract() {
    let program = analyze(
        "value: int = 1\ntry:\n    value += 1\nexcept ValueError:\n    value = 0\nprint(value)\n",
        "entry.py",
    )
    .unwrap();
    assert!(entry_ownership::report(&program).is_empty());
}

struct Case {
    root: PathBuf,
    source: PathBuf,
}
impl Case {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "pyrustc-entry-storage-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("main.py");
        fs::write(&path, source).unwrap();
        Self { root, source: path }
    }
    fn program(&self) -> pyrustc::frontend::Program {
        pyrustc::modules::load_project(&self.source)
            .unwrap()
            .analyze()
            .unwrap_or_else(|e| panic!("{e:?}"))
    }
    fn selected(&self) -> Vec<String> {
        let program = self.program();
        let selected = entry_ownership::report(&program);
        let file = &program.source_map.as_ref().unwrap().files()[0];
        file.symbols
            .iter()
            .filter_map(|(original, generated)| {
                selected.contains_key(generated).then_some(original.clone())
            })
            .collect()
    }
    fn both(&self, expected: &str) {
        for optimize in [false, true] {
            let exe = self.root.join(if optimize {
                "optimized.exe"
            } else {
                "debug.exe"
            });
            let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
            command.arg("build").arg(&self.source).arg("-o").arg(&exe);
            if optimize {
                command.arg("-O");
            }
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let output = Command::new(&exe).env("PATH", "").output().unwrap();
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
    }
    fn rejected_both(&self, diagnostic: &str) {
        for optimize in [false, true] {
            let exe = self.root.join(if optimize {
                "rejected-opt.exe"
            } else {
                "rejected.exe"
            });
            let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
            command.arg("build").arg(&self.source).arg("-o").arg(&exe);
            if optimize {
                command.arg("-O");
            }
            let output = command.output().unwrap();
            assert!(!output.status.success());
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(diagnostic), "{stderr}");
            assert!(
                !stderr.contains("E0381"),
                "frontend failure became Rust uninitialized-local error: {stderr}"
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

#[test]
fn loaded_entry_symbols_select_only_the_original_unobserved_user_names() {
    let case = Case::new(
        r#"
count: int = 3
total: int = 0
index: int
_private: int = 7
_pyrust_module_0_lookalike: int = 8
observed: int = 9
def read() -> int:
    return observed
for index in range(count):
    total += index
print(total, _private, _pyrust_module_0_lookalike, read())
"#,
    );
    assert_eq!(case.selected(), vec!["count", "index", "total"]);
    case.both("3 7 8 9\n");
}

#[test]
fn repeated_shared_worker_regions_keep_reduction_scalars_in_entry_locals() {
    let case = Case::new(
        r#"
from pyrustc.concurrent import spawn, Thread
def fill(values: list[int], start: int, stop: int) -> None:
    index: int
    for index in range(start, stop):
        values.append(index)
count: int = 2
while count > 0:
    values: list[int] = []
    first: Thread[None] = spawn(fill, values, 0, 3)
    second: Thread[None] = spawn(fill, values, 3, 6)
    first.join()
    second.join()
    total: int = 0
    value: int
    for value in values:
        total += value
    print(total)
    count -= 1
print(count)
"#,
    );
    assert_eq!(case.selected(), vec!["count", "total", "value"]);
    case.both("15\n15\n0\n");
}

#[test]
fn workers_closures_and_protected_cleanup_keep_observed_globals_shared() {
    let case = Case::new(
        r#"
from typing import Callable
from pyrustc.concurrent import spawn, Thread
observed: int = 5
captured: int = 6
private: int = 7
def worker() -> int:
    return observed
reader: Callable[[], int] = lambda: captured
thread: Thread[int] = spawn(worker)
print(private, thread.join(), reader())
"#,
    );
    assert_eq!(case.selected(), vec!["private"]);
    case.both("7 5 6\n");
    let case = Case::new("value: int = 1\ntry:\n    value += 1\nfinally:\n    print(value)\n");
    assert!(case.selected().is_empty());
    case.both("2\n");
}

#[test]
fn entry_initialization_proof_does_not_depend_on_loop_or_branch_execution() {
    let program = analyze(
        "value: int = 1\nindex: int\nfor index in range(0):\n    value += index\nprint(value)\n",
        "entry.py",
    )
    .unwrap();
    let selected = entry_ownership::report(&program);
    assert!(selected.contains_key("index") && selected.contains_key("value"));
    let case = Case::new(
        "value: int = 4\nif False:\n    value = 5\nindex: int\nfor index in range(0):\n    value += index\nprint(value)\n",
    );
    case.both("4\n");
}

#[test]
fn augmented_assignment_implicit_read_keeps_the_existing_definition_contract() {
    let uninitialized = Case::new("total: int\ntotal += 1\nprint(total)\n");
    let diagnostics = pyrustc::modules::load_project(&uninitialized.source)
        .unwrap()
        .analyze()
        .unwrap_err();
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("may be read before initialization")),
        "{diagnostics:?}"
    );
    uninitialized.rejected_both("may be read before initialization");
    let initialized = Case::new("total: int = 0\ntotal += 1\nprint(total)\n");
    assert_eq!(initialized.selected(), vec!["total"]);
    initialized.both("1\n");
}

#[test]
fn raw_import_metadata_keeps_hidden_global_slots_observable() {
    for helper in [
        "_pyrust_module_get",
        "_pyrust_import_value",
        "_pyrust_check_import_symbol",
    ] {
        let program = analyze(
            &format!(
                "value: int = 7\nprivate: int = 8\n{helper}(\"value\", \"main\", \"value\")\nprint(private)\n"
            ),
            "entry.py",
        )
        .unwrap();
        let selected = entry_ownership::report(&program);
        assert!(!selected.contains_key("value"), "{helper}");
        assert!(selected.contains_key("private"), "{helper}");
    }
}

#[test]
fn loaded_import_metadata_observes_globals_in_every_execution_scope() {
    let case = Case::new(
        r#"
from typing import Callable
immediate: int = 7
function_value: int = 8
lambda_value: int = 9
class_value: int = 10
generator_value: int = 11
private: int = 12
def read() -> int:
    return _pyrust_import_value("_pyrust_module_0_function_value", "main", "function_value")
reader: Callable[[], int] = lambda: _pyrust_module_get("_pyrust_module_0_lambda_value", "main", "lambda_value")
class Box:
    def get(self) -> int:
        return _pyrust_module_get("_pyrust_module_0_class_value", "main", "class_value")
box: Box = Box()
print(_pyrust_module_get("_pyrust_module_0_immediate", "main", "immediate"), read(), reader(), box.get(), generator_value, private)
"#,
    );
    assert_eq!(case.selected(), vec!["generator_value", "private"]);
    case.both("7 8 9 10 11 12\n");

    // Generator expressions are not a native frontend feature yet. Exercise
    // their storage-analysis scope using the actual project's generated slot,
    // without requiring the compiler to accept an unsupported expression.
    use rustpython_parser::{Parse, ast as p};
    let mut program = case.program();
    let file = &program.source_map.as_ref().unwrap().files()[0];
    let generated = file.symbols["generator_value"].clone();
    let private = file.symbols["private"].clone();
    program.body.extend(
        p::Suite::parse(
            &format!(
                "(_pyrust_module_get(\"{generated}\", \"main\", \"generator_value\") for index in range(1))\n"
            ),
            "main.py",
        )
        .unwrap(),
    );
    let selected = entry_ownership::report(&program);
    assert!(!selected.contains_key(&generated));
    assert!(selected.contains_key(&private));
}

#[test]
fn unresolved_or_escaped_import_helpers_keep_global_storage() {
    let dynamic = analyze(
        "value: int = 7\nsource: str = \"value\"\n_pyrust_check_import_symbol(source, \"main\", \"value\")\nprint(value)\n",
        "entry.py",
    )
    .unwrap();
    assert!(entry_ownership::report(&dynamic).is_empty());

    // Even if a frontend extension permits a helper to escape as a value,
    // storage analysis must not guess which metadata will eventually be used.
    use rustpython_parser::{Parse, ast as p};
    let mut escaped = analyze("value: int = 7\nprint(value)\n", "entry.py").unwrap();
    escaped
        .body
        .extend(p::Suite::parse("callback = _pyrust_module_get\n", "entry.py").unwrap());
    assert!(entry_ownership::report(&escaped).is_empty());
}
