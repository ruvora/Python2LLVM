#![feature(rustc_private)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct NestedCase {
    directory: PathBuf,
    source: PathBuf,
}

#[test]
fn returned_nested_functions_share_nonlocal_mutations_and_arbitrary_control_flow() {
    NestedCase::new(
        r#"
from typing import Callable

def make(start: int) -> Callable[[int], int]:
    value: int = start
    def add(amount: int) -> int:
        nonlocal value
        try:
            if amount < 0:
                raise ValueError("negative")
            value += amount
        except ValueError:
            value -= 1
        finally:
            print("value", value)
        return value
    value += 10
    return add

counter: Callable[[int], int] = make(1)
print(counter(2), counter(-1), counter(3))
"#,
    )
    .assert_stdout("value 13\nvalue 12\nvalue 15\n13 12 15\n");
}

#[test]
fn returned_recursive_and_mutually_recursive_functions_retain_their_cells() {
    NestedCase::new(
        r#"
from typing import Callable

def make_factorial() -> Callable[[int], int]:
    def factorial(value: int) -> int:
        if value <= 1:
            return 1
        return value * factorial(value - 1)
    return factorial

def make_even() -> Callable[[int], bool]:
    def even(value: int) -> bool:
        if value == 0:
            return True
        return odd(value - 1)
    def odd(value: int) -> bool:
        if value == 0:
            return False
        return even(value - 1)
    return even

factorial: Callable[[int], int] = make_factorial()
even: Callable[[int], bool] = make_even()
print(factorial(6), even(10), even(9))
"#,
    )
    .assert_stdout("720 True False\n");
}

#[test]
fn closures_can_read_later_declarations_and_return_lambdas_from_nested_calls() {
    NestedCase::new(
        r#"
from typing import Callable

def factory() -> Callable[[], Callable[[], int]]:
    def make() -> Callable[[], int]:
        return lambda: value
    value: int = 8
    return make

make: Callable[[], Callable[[], int]] = factory()
read: Callable[[], int] = make()
print(read())
"#,
    )
    .assert_stdout("8\n");
}

#[test]
fn nested_coroutines_and_generators_retain_captured_parent_environments() {
    NestedCase::new(
        r#"
from typing import Callable, Iterator
from asyncio import run, sleep, Coroutine

def make_async(base: int) -> Callable[[], Coroutine[int]]:
    async def worker() -> int:
        await sleep(0)
        return base
    return worker

def make_stream(base: int) -> Iterator[int]:
    def values() -> Iterator[int]:
        yield base
        yield base + 1
    return values()

worker: Callable[[], Coroutine[int]] = make_async(7)
stream: Iterator[int] = make_stream(10)
print(run(worker()), run(worker()))
print(list(stream))
"#,
    )
    .assert_stdout("7 7\n[10, 11]\n");
}

#[test]
fn redefined_functions_preserve_aliases_and_local_definitions_shadow_global_functions() {
    NestedCase::new(
        r#"
from typing import Callable

def value() -> int:
    return 100

def make() -> tuple[Callable[[], int], Callable[[], int]]:
    def value() -> int:
        return 1
    old: Callable[[], int] = value
    def value() -> int:
        return 2
    return (old, value)

pair: tuple[Callable[[], int], Callable[[], int]] = make()
print(pair[0](), pair[1](), value())
"#,
    )
    .assert_stdout("1 2 100\n");
}

#[test]
fn functions_defined_in_loops_share_late_bound_cells_and_function_identity() {
    NestedCase::new(
        r#"
from typing import Callable

def make() -> list[Callable[[], int]]:
    values: list[Callable[[], int]] = []
    def read() -> int:
        return -1
    index: int
    for index in range(3):
        def read() -> int:
            return index
        values.append(read)
    print(values[0] is values[1], read is values[2])
    return values

values: list[Callable[[], int]] = make()
print(values[0](), values[1](), values[2]())
"#,
    )
    .assert_stdout("False True\n2 2 2\n");
}

#[test]
fn reading_an_uninitialized_enclosing_cell_raises_name_error() {
    NestedCase::new(
        r#"
def outer() -> None:
    def read() -> int:
        return value
    try:
        print(read())
    except NameError:
        print("free name error")
    value: int = 9
    print(read())

outer()
"#,
    )
    .assert_stdout("free name error\n9\n");
}

#[test]
fn captured_exception_aliases_are_cleared_when_the_handler_ends() {
    NestedCase::new(
        r#"
from typing import Callable

def make() -> Callable[[], str]:
    result: Callable[[], str] = lambda: "fallback"
    try:
        raise ValueError("captured")
    except ValueError as error:
        def read() -> str:
            return str(error)
        print(read())
        result = read
    return result

read: Callable[[], str] = make()
try:
    print(read())
except NameError:
    print("cleared")
"#,
    )
    .assert_stdout("captured\ncleared\n");
}

impl NestedCase {
    fn new(program: &str) -> Self {
        let directory = loop {
            let id = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let candidate =
                std::env::temp_dir().join(format!("pyrustc nested {} {id}", std::process::id()));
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
            "nested compilation failed for {}\n{}",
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
            "nested program failed for {}\n{}",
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

impl Drop for NestedCase {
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
                "nested process exceeded its deadline\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
