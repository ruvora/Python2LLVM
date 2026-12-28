#![feature(rustc_private)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct GeneratorCase {
    directory: PathBuf,
    source: PathBuf,
}

#[test]
fn ordinary_loops_nested_yields_and_lazy_start() {
    GeneratorCase::new(
        r#"
from typing import Iterator

def values(limit: int) -> Iterator[int]:
    print("start")
    outer: int
    for outer in range(limit):
        index: int = 0
        while index < 2:
            yield outer * 10 + index
            index += 1

stream: Iterator[int] = values(2)
print("created")
print(next(stream))
value: int
for value in stream:
    print(value)
print(next(stream, 99))
"#,
    )
    .assert_stdout("created\nstart\n0\n1\n10\n11\n99\n");
}

#[test]
fn typed_send_yield_from_return_and_forwarded_throw() {
    GeneratorCase::new(
        r#"
from typing import Generator

def child() -> Generator[int, int, int]:
    try:
        received: int = yield 1
        yield received
    except ValueError:
        yield 8
    return 42

def parent() -> Generator[int, int, None]:
    returned: int = yield from child()
    print("return", returned)
    yield 100

stream: Generator[int, int, None] = parent()
print(next(stream))
print(stream.send(7))
print(stream.throw(ValueError("injected")))
print(next(stream))
stream.close()
"#,
    )
    .assert_stdout("1\n7\n8\nreturn 42\n100\n");
}

#[test]
fn explicit_close_and_last_handle_drop_execute_finally() {
    GeneratorCase::new(
        r#"
from typing import Iterator

def values(label: str) -> Iterator[int]:
    try:
        yield 1
        yield 2
    finally:
        print("closed", label)

def local() -> None:
    stream: Iterator[int] = values("local")
    print(next(stream))

stream: Iterator[int] = values("explicit")
print(next(stream))
stream.close()
stream.close()
local()
print("done")
"#,
    )
    .assert_stdout("1\nclosed explicit\n1\nclosed local\ndone\n");
}

#[test]
fn program_exit_closes_generators_nested_in_global_containers() {
    GeneratorCase::new(
        r#"
from typing import Iterator

def values() -> Iterator[int]:
    try:
        yield 1
    finally:
        print("global cleanup")

streams: list[Iterator[int]] = [values()]
print(next(streams[0]))
print("end")
"#,
    )
    .assert_stdout("1\nend\nglobal cleanup\n");
}

#[test]
fn iterable_delegation_and_generator_alias_identity() {
    GeneratorCase::new(
        r#"
from typing import Iterator

def values() -> Iterator[int]:
    yield from [2, 3]
    yield from range(4, 6)

stream: Iterator[int] = values()
alias: Iterator[int] = iter(stream)
print(stream is alias)
print(list(alias))
items: Iterator[int] = iter([7, 8])
print(next(items), next(items), next(items, -1))
"#,
    )
    .assert_stdout("True\n[2, 3, 4, 5]\n7 8 -1\n");
}

#[test]
fn throw_close_errors_and_stop_iteration_conversion() {
    GeneratorCase::new(
        r#"
from typing import Iterator

def broken() -> Iterator[int]:
    yield 1
    raise StopIteration("body")

def ignores_close() -> Iterator[int]:
    try:
        yield 1
    except GeneratorExit:
        yield 2

stream: Iterator[int] = broken()
print(next(stream))
try:
    next(stream)
except RuntimeError as error:
    print(error)
other: Iterator[int] = ignores_close()
print(next(other))
try:
    other.close()
except RuntimeError as error:
    print(error)
other.close()
"#,
    )
    .assert_stdout("1\ngenerator raised StopIteration\n1\ngenerator ignored GeneratorExit\n");
}

#[test]
fn suspended_exception_handlers_do_not_leak_into_callers() {
    GeneratorCase::new(
        r#"
from typing import Iterator

def values() -> Iterator[int]:
    try:
        raise ValueError("generator")
    except ValueError:
        yield 1
        try:
            raise
        except ValueError as error:
            print(error)

stream: Iterator[int] = values()
try:
    raise TypeError("caller")
except TypeError:
    print(next(stream))
    try:
        raise
    except TypeError as error:
        print(error)
print(next(stream, 9))
"#,
    )
    .assert_stdout("1\ncaller\ngenerator\n9\n");
}

#[test]
fn delegated_close_runs_inner_and_outer_finally_in_order() {
    GeneratorCase::new(
        r#"
from typing import Iterator

def child() -> Iterator[int]:
    try:
        yield 1
    finally:
        print("child")

def parent() -> Iterator[int]:
    try:
        yield from child()
    finally:
        print("parent")

stream: Iterator[int] = parent()
print(next(stream))
stream.close()
"#,
    )
    .assert_stdout("1\nchild\nparent\n");
}

#[test]
fn next_default_is_evaluated_before_resuming_and_can_have_another_type() {
    GeneratorCase::new(
        r#"
from typing import Iterator

def values() -> Iterator[int]:
    print("resume")
    yield 4

def fallback() -> str:
    print("default")
    return "empty"

stream: Iterator[int] = values()
first: int | str = next(stream, fallback())
second: int | str = next(stream, fallback())
print(first, second)
"#,
    )
    .assert_stdout("default\nresume\ndefault\n4 empty\n");
}

#[test]
fn generator_methods_and_returned_generator_keep_instance_parameters_alive() {
    GeneratorCase::new(
        r#"
from typing import Iterator

class Values:
    base: int

    def __init__(self, base: int) -> None:
        self.base = base

    def generate(self) -> Iterator[int]:
        yield self.base
        self.base += 1
        yield self.base

def make() -> Iterator[int]:
    owner: Values = Values(10)
    return owner.generate()

stream: Iterator[int] = make()
print(next(stream), next(stream), next(stream, -1))
"#,
    )
    .assert_stdout("10 11 -1\n");
}

#[test]
fn breaking_a_loop_preserves_a_separately_referenced_generator() {
    GeneratorCase::new(
        r#"
from typing import Iterator

def values() -> Iterator[int]:
    try:
        yield 1
        yield 2
    finally:
        print("cleanup")

stream: Iterator[int] = values()
value: int
for value in stream:
    print(value)
    break
print("after break", next(stream))
stream.close()
"#,
    )
    .assert_stdout("1\nafter break 2\ncleanup\n");
}

#[test]
fn exhausted_none_returning_delegates_and_iterator_method_errors() {
    GeneratorCase::new(
        r#"
from typing import Iterator

def child() -> Iterator[int]:
    yield 1

def parent(stream: Iterator[int]) -> Iterator[int]:
    yield from stream
    yield from stream
    yield 2

stream: Iterator[int] = parent(child())
print(list(stream))
items: Iterator[int] = iter([3])
try:
    items.send(None)
except AttributeError:
    print("iterator has no send")
print(next(items))
"#,
    )
    .assert_stdout("[1, 2]\niterator has no send\n3\n");
}

#[test]
fn close_leaves_suspended_with_blocks_through_the_python_exit_protocol() {
    GeneratorCase::new(r#"
from typing import Iterator
from types import TracebackType

class Manager:
    def __enter__(self) -> int:
        print("enter")
        return 6

    def __exit__(self, kind: type[Exception] | None, error: Exception | None, traceback: TracebackType | None) -> bool:
        print("exit", isinstance(error, GeneratorExit))
        return False

def values() -> Iterator[int]:
    value: int
    try:
        with Manager() as value:
            yield value
    finally:
        print("finally")

stream: Iterator[int] = values()
print(next(stream))
stream.close()
"#).assert_stdout("enter\n6\nexit True\nfinally\n");
}

#[test]
fn existing_delegate_handles_preserve_first_return_and_then_produce_none() {
    GeneratorCase::new(
        r#"
from typing import Generator

def child() -> Generator[int, None, tuple[int, int]]:
    yield 1
    return (4, 2)

def parent(stream: Generator[int, None, tuple[int, int]]) -> Generator[int, None, None]:
    first: tuple[int, int] | None = yield from stream
    second: tuple[int, int] | None = yield from stream
    print(first, second)
    yield 2

stream: Generator[int, None, None] = parent(child())
print(list(stream))
"#,
    )
    .assert_stdout("(4, 2) None\n[1, 2]\n");
}

#[test]
fn stop_iteration_values_preserve_managed_identity_and_union_return_types() {
    GeneratorCase::new(
        r#"
from typing import Generator

def values(shared: list[int]) -> Generator[int, None, list[int]]:
    yield 1
    return shared

shared: list[int] = [4, 2]
stream: Generator[int, None, list[int]] = values(shared)
print(next(stream))
try:
    next(stream)
except StopIteration as error:
    result: list[int] | None = error.value
    if isinstance(result, list[int]):
        print(result is shared)
        result.append(9)
print(shared)
try:
    next(stream)
except StopIteration as exhausted:
    print(exhausted.value)
"#,
    )
    .assert_stdout("1\nTrue\n[4, 2, 9]\nNone\n");
}

#[test]
fn explicitly_constructed_stop_iteration_preserves_local_callable_payloads() {
    GeneratorCase::new(
        r#"
from typing import Callable

def make(value: int) -> Callable[[], int]:
    return lambda: value

callback: Callable[[], int] = make(7)
try:
    raise StopIteration(callback)
except StopIteration as error:
    value: Callable[[], int] | None = error.value
    if value is not None:
        print(value is callback, value())
"#,
    )
    .assert_stdout("True 7\n");
}

impl GeneratorCase {
    fn new(program: &str) -> Self {
        let directory = loop {
            let id = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let candidate =
                std::env::temp_dir().join(format!("pyrustc generator {} {id}", std::process::id()));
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
            "generator compilation failed for {}\n{}",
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
            "generator program failed for {}\n{}",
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

impl Drop for GeneratorCase {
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
                "generator process exceeded its deadline\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
