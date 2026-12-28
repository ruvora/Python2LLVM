#![feature(rustc_private)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

#[test]
fn a_cancelled_gather_child_does_not_mark_or_cancel_the_group() {
    AsyncCase::new(
        r#"
from asyncio import run, sleep, gather, create_task, Task, CancelledError

async def worker() -> int:
    try:
        await sleep(100)
        return 1
    finally:
        print("child cleanup")

async def good() -> int:
    return 2

async def main() -> None:
    child: Task[int] = create_task(worker())
    await sleep(0)
    child.cancel()
    group: Task[list[int]] = gather(child, good())
    try:
        await group
    except CancelledError:
        print(group.cancelled(), child.cancelled())

run(main())
"#,
    )
    .assert_stdout("child cleanup\nFalse True\n");
}

#[test]
fn dynamic_gather_return_exceptions_preserves_error_or_raise_behavior() {
    AsyncCase::new(
        r#"
from asyncio import run, gather

async def failed() -> int:
    raise ValueError("value")

async def choose(flag: bool) -> None:
    try:
        result: list[int | Exception] = await gather(failed(), return_exceptions=flag)
        print(result[0])
    except ValueError:
        print("raised")

async def main() -> None:
    await choose(True)
    await choose(False)
    print(await gather())

run(main())
"#,
    )
    .assert_stdout("value\nraised\n[]\n");
}

#[test]
fn gather_runs_all_inputs_concurrently_preserves_order_and_deduplicates_aliases() {
    AsyncCase::new(
        r#"
from asyncio import run, sleep, gather, create_task, Coroutine, Task

async def number() -> int:
    print("number start")
    await sleep(0)
    print("number end")
    return 4

async def text() -> str:
    print("text start")
    await sleep(0)
    print("text end")
    return "answer"

async def main() -> None:
    shared: Coroutine[int] = number()
    existing: Task[str] = create_task(text())
    result: list[int | str] = await gather(shared, existing, shared)
    print(result)

run(main())
"#,
    )
    .assert_stdout("text start\nnumber start\ntext end\nnumber end\n[4, 'answer', 4]\n");
}

#[test]
fn gather_can_return_exception_objects_and_default_propagates_without_waiting() {
    AsyncCase::new(
        r#"
from asyncio import run, sleep, gather

async def slow() -> int:
    try:
        print("slow start")
        await sleep(100)
        return 1
    finally:
        print("slow cleanup")

async def failed() -> int:
    raise ValueError("failure")

async def good() -> int:
    return 3

async def main() -> None:
    results: list[int | Exception] = await gather(good(), failed(), return_exceptions=True)
    print(results[0], results[1], isinstance(results[1], ValueError))
    try:
        await gather(slow(), failed())
    except ValueError as error:
        print("caught", error)

run(main())
"#,
    )
    .assert_stdout("3 failure True\nslow start\ncaught failure\nslow cleanup\n");
}

#[test]
fn cancelling_gather_cancels_each_child_and_runs_finally() {
    AsyncCase::new(
        r#"
from asyncio import run, sleep, gather, Task, CancelledError

async def worker(value: int) -> int:
    try:
        print("start", value)
        await sleep(100)
        return value
    finally:
        print("cleanup", value)

async def main() -> None:
    group: Task[list[int]] = gather(worker(1), worker(2))
    await sleep(0)
    group.cancel()
    try:
        await group
    except CancelledError:
        print("cancelled")

run(main())
"#,
    )
    .assert_stdout("start 1\nstart 2\ncleanup 1\ncleanup 2\ncancelled\n");
}

#[test]
fn custom_async_iterators_await_each_step_and_preserve_break_else() {
    AsyncCase::new(
        r#"
from asyncio import run, sleep
from typing import Self

class Counter:
    current: int
    limit: int

    def __init__(self, limit: int) -> None:
        self.current = 0
        self.limit = limit

    def __aiter__(self) -> Self:
        print("aiter")
        return self

    async def __anext__(self) -> int:
        await sleep(0)
        if self.current >= self.limit:
            raise StopAsyncIteration()
        self.current += 1
        return self.current

async def main() -> None:
    value: int
    async for value in Counter(3):
        if value == 2:
            continue
        print(value)
    else:
        print("exhausted")
    async for value in Counter(3):
        print("break", value)
        break
    else:
        print("wrong")
    print("done")

run(main())
"#,
    )
    .assert_stdout("aiter\n1\n3\nexhausted\naiter\nbreak 1\ndone\n");
}

#[test]
fn asynchronous_iteration_errors_follow_surrounding_exception_and_finally_paths() {
    AsyncCase::new(
        r#"
from asyncio import run, sleep
from typing import Self

class Broken:
    def __aiter__(self) -> Self:
        return self

    async def __anext__(self) -> int:
        await sleep(0)
        raise ValueError("async next")

async def main() -> None:
    value: int
    try:
        async for value in Broken():
            print(value)
    except ValueError as error:
        print(error)
    finally:
        await sleep(0)
        print("finally")

run(main())
"#,
    )
    .assert_stdout("async next\nfinally\n");
}

struct AsyncCase {
    directory: PathBuf,
    source: PathBuf,
}

impl AsyncCase {
    fn new(program: &str) -> Self {
        let directory = loop {
            let id = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let candidate =
                std::env::temp_dir().join(format!("pyrustc async {} {id}", std::process::id()));
            match fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create {}: {error}", candidate.display()),
            }
        };
        let source = directory.join("program.py");
        fs::write(&source, program).expect("write async Python source");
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
            "async compilation failed for {}\n{}",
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
            "async program failed for {}\n{}",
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

impl Drop for AsyncCase {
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
                "async process exceeded its deadline\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn async_tasks_overlap_at_real_await_points() {
    AsyncCase::new(
        r#"from asyncio import run, create_task, sleep, Task

async def worker(value: int) -> int:
    print("start", value)
    await sleep(0)
    print("end", value)
    return value * 2

async def main() -> int:
    first: Task[int] = create_task(worker(2))
    second: Task[int] = create_task(worker(3))
    left: int = await first
    right: int = await second
    return left + right

print(run(main()))
"#,
    )
    .assert_stdout("start 2\nstart 3\nend 2\nend 3\n10\n");
}

#[test]
fn coroutine_values_keep_identity_and_reject_repeated_await() {
    AsyncCase::new(
        r#"from asyncio import run, sleep, Coroutine

async def answer() -> int:
    await sleep(0)
    return 7

coroutine: Coroutine[int] = answer()
alias: Coroutine[int] = coroutine
print(coroutine is alias)
print(run(alias))
try:
    print(run(coroutine))
except RuntimeError:
    print("already awaited")
"#,
    )
    .assert_stdout("True\n7\nalready awaited\n");
}

#[test]
fn task_results_can_be_joined_more_than_once() {
    AsyncCase::new(
        r#"import asyncio as aio
from asyncio import Task

async def worker() -> int:
    await aio.sleep(0)
    return 4

async def main() -> int:
    task: Task[int] = aio.create_task(worker())
    first: int = await task
    second: int = await task.join()
    print(task.done(), task.cancelled(), task.result())
    return first + second

print(aio.run(main()))
"#,
    )
    .assert_stdout("True False 4\n8\n");
}

#[test]
fn cancellation_runs_finally_that_itself_awaits() {
    AsyncCase::new(
        r#"from asyncio import run, create_task, sleep, Task, CancelledError

async def worker() -> int:
    try:
        print("entered")
        await sleep(100)
        return 99
    finally:
        await sleep(0)
        print("cleaned")

async def main() -> None:
    task: Task[int] = create_task(worker())
    await sleep(0)
    print(task.cancel())
    try:
        value: int = await task
        print(value)
    except CancelledError:
        print("cancelled")
    print(task.cancelled())

run(main())
"#,
    )
    .assert_stdout("entered\nTrue\ncleaned\ncancelled\nTrue\n");
}

#[test]
fn awaiting_preserves_shared_objects_and_exception_handlers() {
    AsyncCase::new(
        r#"from asyncio import run, sleep

async def change(values: list[int]) -> None:
    alias: list[int] = values
    await sleep(0)
    alias.append(3)
    raise ValueError("failed after changing")

async def main() -> None:
    values: list[int] = [1, 2]
    try:
        await change(values)
    except ValueError:
        print(values)
        await sleep(0)
        print("handled")

run(main())
"#,
    )
    .assert_stdout("[1, 2, 3]\nhandled\n");
}

#[test]
fn await_in_a_synchronous_function_has_a_python_source_diagnostic() {
    let case = AsyncCase::new("def wrong() -> int:\n    return await 1\n");
    let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
    command.arg("check").arg(&case.source);
    let output = run_with_deadline(command);
    assert_eq!(output.status.code(), Some(1));
    let diagnostic = String::from_utf8(output.stderr).unwrap();
    assert!(diagnostic.contains(&format!("{}:2:", case.source.display())));
    assert!(diagnostic.contains("await is only valid inside an async function"));
}
