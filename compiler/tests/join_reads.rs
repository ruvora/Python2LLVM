#![feature(rustc_private)]
use pyrustc::{join_reads, modules::load_project};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

const WORKER: &str = r#"
from pyrustc.concurrent import spawn, Thread
def fill(values: list[int], start: int, stop: int) -> None:
    index: int
    for index in range(start, stop):
        values.append(index)
"#;

fn selected(source: &str) -> Vec<String> {
    let case = Case::new(source);
    let project = load_project(&case.source).unwrap_or_else(|e| panic!("{e:?}"));
    let program = project.analyze().unwrap_or_else(|e| panic!("{e:?}"));
    join_reads::report(&program)
        .into_values()
        .map(|n| n.strip_prefix("_pyrust_module_0_").unwrap_or(&n).to_owned())
        .collect()
}

#[test]
fn fresh_lists_require_every_explicit_worker_to_join() {
    let suffix = r#"
values: list[int] = []
first: Thread[None] = spawn(fill, values, 0, 3)
second: Thread[None] = spawn(fill, values, 3, 6)
first.join()
SECOND_JOIN
total: int = 0
value: int
for value in values:
    total += value
"#;
    let source = format!("{WORKER}{}", suffix.replace("SECOND_JOIN", "second.join()"));
    assert_eq!(selected(&source), vec!["values"]);
    let source = format!("{WORKER}{}", suffix.replace("SECOND_JOIN", "pass"));
    assert!(selected(&source).is_empty());
    let source = format!(
        "{WORKER}{}",
        suffix.replace("SECOND_JOIN", "second.join()\nalias: list[int] = values")
    );
    assert!(selected(&source).is_empty());
    let source = format!(
        "{WORKER}{}",
        suffix.replace("SECOND_JOIN", "if True:\n    second.join()")
    );
    assert!(selected(&source).is_empty());
}

#[test]
fn repeated_fresh_regions_are_proved_without_carrying_facts_across_branches() {
    let source = format!(
        r#"{WORKER}
count: int = 2
while count > 0:
    if count == 9:
        print(0)
    else:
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
"#
    );
    assert_eq!(selected(&source), vec!["values"]);
}

#[test]
fn callbacks_defaults_global_access_and_indirect_workers_keep_ordinary_iteration() {
    let tail = r#"
values: list[int] = []
first: Thread[None] = spawn(fill, values, 0, 3)
first.join()
total: int = 0
value: int
for value in values:
    BODY
"#;
    let source = format!(
        "{WORKER}{}",
        tail.replace("BODY", "values.append(9)\n    total += value")
    );
    assert!(selected(&source).is_empty());
    let source = format!(
        "{WORKER}{}",
        tail.replace("BODY", "print(value)\n    total += value")
    );
    assert!(selected(&source).is_empty());
    let source = format!(
        "{}{}",
        WORKER.replace("stop: int)", "stop: int = 3)"),
        tail.replace("BODY", "total += value")
    );
    assert!(selected(&source).is_empty());
    let source = format!(
        "{WORKER}\ndef observe() -> int:\n    return len(values)\n{}",
        tail.replace("BODY", "total += value")
    );
    assert!(selected(&source).is_empty());
    let source = format!(
        "{WORKER}{}",
        tail.replace("first.join()", "alias: Thread[None] = first\nalias.join()")
            .replace("BODY", "total += value")
    );
    assert!(selected(&source).is_empty());
}

#[test]
fn helper_calls_and_handle_rebindings_cannot_join_a_different_worker_by_name() {
    let base = format!(
        r#"{WORKER}
def replace_handle() -> None:
    global first
    first = second
values: list[int] = []
other: list[int] = []
first: Thread[None] = spawn(fill, values, 0, 3)
second: Thread[None] = spawn(fill, other, 0, 3)
REPLACE
first.join()
total: int = 0
value: int
for value in values:
    total += value
"#
    );
    assert!(selected(&base.replace("REPLACE", "replace_handle()")).is_empty());
    assert!(selected(&base.replace("REPLACE", "first = second")).is_empty());
    // Manual internal wrappers must not hide a callback which passes the list
    // to an unjoined writer. This is analysis-only: the deliberately waiting
    // writer would deadlock if the read loop incorrectly held its guard.
    let hidden = r#"
from pyrustc.concurrent import spawn, Thread
ready: bool = False
done: bool = False
extra: Thread[None]
def fill(p: list[int], a: int, b: int) -> None:
    i: int
    for i in range(a, b):
        p.append(i)
def late(p: list[int]) -> None:
    global ready, done
    while not ready:
        pass
    p.append(99)
    done = True
def reset(p: list[int]) -> _pyrust_ModuleEpoch:
    global extra
    extra = _pyrust_concurrent_spawn(late, p)
    return _pyrust_native_epoch()
values: list[int] = []
other: list[int] = []
first: Thread[None] = spawn(fill, values, 0, 1)
scratch: Thread[None] = (_pyrust_alias_epoch_guard(reset(values)), _pyrust_concurrent_spawn(fill, other, 0, 0))[1]
first.join()
scratch.join()
value: int
total: int = 0
for value in values:
    ready = True
    while not done:
        pass
    total += value
print(total)
"#;
    assert!(selected(hidden).is_empty());
}

#[test]
fn joined_read_guard_releases_before_else_break_and_subsequent_mutation() {
    let source = format!(
        r#"{WORKER}
def all_values() -> None:
    values: list[int] = []
    worker: Thread[None] = spawn(fill, values, 1, 4)
    worker.join()
    total: int = 0
    value: int
    for value in values:
        total += value
    else:
        values.append(9)
    print(total, len(values))
def first_value() -> None:
    values: list[int] = []
    worker: Thread[None] = spawn(fill, values, 1, 4)
    worker.join()
    total: int = 0
    value: int
    for value in values:
        total += value
        break
    else:
        total += 100
    values.append(9)
    print(total, len(values))
def fail() -> int:
    values: list[int] = []
    worker: Thread[None] = spawn(fill, values, 1, 3)
    worker.join()
    total: int = 9223372036854775807
    value: int
    for value in values:
        total += value
    return total
all_values()
first_value()
try:
    fail()
except OverflowError:
    print("overflow")
"#
    );
    assert_eq!(selected(&source).len(), 3);
    Case::new(&source).both("6 4\n1 4\noverflow\n");
}

#[test]
fn mutation_callbacks_fall_back_and_continue_observing_appended_items() {
    let source = format!(
        r#"{WORKER}
def add(values: list[int]) -> None:
    values.append(9)
def use() -> None:
    values: list[int] = []
    worker: Thread[None] = spawn(fill, values, 1, 3)
    worker.join()
    total: int = 0
    value: int
    for value in values:
        if value == 1:
            add(values)
        total += value
    print(total, len(values))
use()
"#
    );
    assert!(selected(&source).is_empty());
    Case::new(&source).both("12 3\n");
}

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Case {
    root: PathBuf,
    source: PathBuf,
}
impl Case {
    fn new(source: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pyrustc-joined-read-{}-{}",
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
            let mut child = Command::new(&exe)
                .env("PATH", "")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            while child.try_wait().unwrap().is_none() {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("joined read did not release its guard");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let output = child.wait_with_output().unwrap();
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
}
impl Drop for Case {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
