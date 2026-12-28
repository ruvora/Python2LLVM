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
const PHASE: &str = r#"
values: list[int] = []
ALIAS
first: Thread[None] = spawn(fill, values, 0, 3)
second: Thread[None] = spawn(fill, values, 3, 6)
OBSERVE
first.join()
SECOND_JOIN
total: int = 0
value: int
for value in values:
    total += value
print(total, len(values))
"#;
fn phase() -> String {
    PHASE
        .replace("ALIAS", "pass")
        .replace("OBSERVE", "pass")
        .replace("SECOND_JOIN", "second.join()")
}
fn batches(source: &str) -> usize {
    let case = Case::new(source);
    let project = load_project(&case.source).unwrap_or_else(|e| panic!("{e:?}"));
    let program = project.analyze().unwrap_or_else(|e| panic!("{e:?}"));
    join_reads::append_batches(&program).len()
}

#[test]
fn only_a_complete_closed_append_phase_selects_both_spawns() {
    assert_eq!(batches(&format!("{WORKER}{}", phase())), 2);
    for changed in [
        phase().replace("second.join()", "pass"),
        phase().replace(
            "first: Thread[None]",
            "alias: list[int] = values\nfirst: Thread[None]",
        ),
        phase().replace("first.join()", "print(len(values))\nfirst.join()"),
        phase().replace("first.join()", "print(values is values)\nfirst.join()"),
    ] {
        assert_eq!(batches(&format!("{WORKER}{changed}")), 0);
    }
}

#[test]
fn while_waits_globals_defaults_and_indirect_workers_keep_per_append_locking() {
    let while_worker = WORKER.replace("    for index in range(start, stop):\n        values.append(index)",
        "    index = start\n    while index < stop:\n        values.append(index)\n        index += 1");
    assert_eq!(batches(&format!("{while_worker}{}", phase())), 0);
    let global_worker = WORKER
        .replace("def fill", "offset: int = 1\ndef fill")
        .replace("values.append(index)", "values.append(index + offset)");
    assert_eq!(batches(&format!("{global_worker}{}", phase())), 0);
    let defaults = WORKER.replace("stop: int)", "stop: int = 6)");
    assert_eq!(batches(&format!("{defaults}{}", phase())), 0);
    let indirect = phase()
        .replace(
            "values: list[int] = []",
            "alias: Callable[[list[int], int, int], None] = fill\nvalues: list[int] = []",
        )
        .replace("spawn(fill,", "spawn(alias,");
    assert_eq!(
        batches(&format!("from typing import Callable\n{WORKER}{indirect}")),
        0
    );
    // The frontend API can also receive an already-resolved builtin spawn.
    // A user global called range is still a global read, not the builtin.
    let raw = r#"
range: int = 1
def fill(values: list[int], start: int, stop: int) -> None:
    values.append(range)
values: list[int] = []
first: Thread[None] = _pyrust_concurrent_spawn(fill, values, 0, 3)
first.join()
value: int
total: int = 0
for value in values:
    total += value
"#;
    let program =
        pyrustc::frontend::analyze(raw, "raw_builtin.py").unwrap_or_else(|e| panic!("{e:?}"));
    assert!(join_reads::append_batches(&program).is_empty());
}

#[test]
fn every_iteration_must_create_a_new_closed_region() {
    let body = phase()
        .lines()
        .map(|line| format!("    {line}\n"))
        .collect::<String>();
    let source =
        format!("{WORKER}\nremaining: int = 2\nwhile remaining > 0:\n{body}    remaining -= 1\n");
    assert_eq!(batches(&source), 2);
    Case::new(&source).both("15 6\n15 6\n");
}

#[test]
fn batched_worker_return_and_loop_control_keep_values_and_source_callable_identity() {
    let worker = WORKER.replace("        values.append(index)",
        "        if index == 1:\n            continue\n        values.append(index)\n        if index == 2:\n            return");
    let source = format!("{worker}{}\nprint(fill is fill)\n", phase());
    assert_eq!(batches(&source), 2);
    Case::new(&source).both("14 5\nTrue\n");
}

#[test]
fn python_overflow_in_a_selected_worker_releases_the_batch_before_join_returns_error() {
    let source = r#"
from pyrustc.concurrent import spawn, Thread
def fill(values: list[int], start: int, stop: int) -> None:
    index: int
    total: int = 9223372036854775807
    for index in range(start, stop):
        values.append(index)
        total += 1
def run() -> None:
    values: list[int] = []
    first: Thread[None] = spawn(fill, values, 0, 3)
    first.join()
    value: int
    total: int = 0
    for value in values:
        total += value
try:
    run()
except OverflowError:
    print("overflow")
"#;
    assert_eq!(batches(source), 1);
    Case::new(source).both("overflow\n");
}

struct Case {
    root: PathBuf,
    source: PathBuf,
}
impl Case {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "pyrustc-append-batch-{}-{}",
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
            let mut build = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
            build.arg("build").arg(&self.source).arg("-o").arg(&exe);
            if optimize {
                build.arg("-O");
            }
            let output = build.output().unwrap();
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
                    panic!("append batch worker did not terminate");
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
