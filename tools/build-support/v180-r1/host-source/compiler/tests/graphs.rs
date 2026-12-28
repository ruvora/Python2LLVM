#![feature(rustc_private)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct GraphCase {
    directory: PathBuf,
    source: PathBuf,
}

#[test]
fn task_results_reject_returned_and_raised_self_references_and_keep_valid_result_edges() {
    GraphCase::new(
        r#"
from asyncio import run, create_task, sleep, Task

job: Task[Exception] | None = None

async def returns() -> Exception:
    await sleep(0)
    return Exception(job)

async def raises() -> Exception:
    await sleep(0)
    raise RuntimeError(job)

async def ordinary(values: list[Task[Exception]]) -> Exception:
    return Exception(values)

async def main() -> None:
    global job
    returned: Task[Exception] = create_task(returns())
    job = returned
    try:
        await returned
    except ValueError:
        print("returned cycle")
    raised: Task[Exception] = create_task(raises())
    job = raised
    try:
        await raised
    except ValueError:
        print("raised cycle")
    values: list[Task[Exception]] = []
    valid: Task[Exception] = create_task(ordinary(values))
    result: Exception = await valid
    print(result is valid.result())
    try:
        values.append(valid)
    except ValueError:
        print("cached result cycle")

run(main())
"#,
    )
    .assert_stdout("returned cycle\nraised cycle\nTrue\ncached result cycle\n");
}

#[test]
fn suspended_call_argument_temps_keep_old_capture_edges_after_nonlocal_rebinding() {
    GraphCase::new(
        r#"
from typing import Callable
from asyncio import run, create_task, sleep, Task

def make(owner: list[Task[int]]) -> Callable[[], int]:
    return lambda: len(owner)
def use(callback: Callable[[], int], ignored: None) -> int:
    return callback()

async def worker(owner: list[Task[int]]) -> int:
    async def pause() -> None:
        nonlocal owner
        owner = []
        await sleep(0)
    return use(make(owner), await pause())

async def main() -> None:
    items: list[Task[int]] = []
    child: Task[int] = create_task(worker(items))
    await sleep(0)
    try:
        items.append(child)
        print("cycle accepted")
    except ValueError:
        print("cycle rejected")
    print(await child)

run(main())
"#,
    )
    .assert_stdout("cycle rejected\n0\n");
}

#[test]
fn synchronous_self_task_arguments_do_not_create_suspended_cycles() {
    GraphCase::new(r#"
from asyncio import run, create_task, sleep, Task, CancelledError
job: Task[int] | None = None
def use(value: Task[int]) -> int:
    return int(value.done())
def use_pending(value: Task[int], ignored: None) -> int:
    return int(value.done())
async def worker() -> int:
    if job is not None:
        print("plain", use(job))
        print("star", use(*[job]))
        print("keywords", use(**{"value": job}))
        print("cancel", job.cancel())
    return 7
async def suspended_worker() -> int:
    if job is not None:
        try:
            use_pending(*[job], ignored=await sleep(0))
        except ValueError:
            print("await star rejected")
        try:
            use_pending(**{"value": job}, ignored=await sleep(0))
        except ValueError:
            print("await keywords rejected")
    return 8
async def main() -> None:
    global job
    child: Task[int] = create_task(worker())
    job = child
    try:
        print(await child)
    except CancelledError:
        print("cancelled")
    suspended: Task[int] = create_task(suspended_worker())
    job = suspended
    print(await suspended)
run(main())
"#).assert_stdout("plain 0\nstar 0\nkeywords 0\ncancel True\ncancelled\nawait star rejected\nawait keywords rejected\n8\n");
}

#[test]
fn dynamic_argument_packs_and_saved_callees_release_old_edges_after_each_call() {
    GraphCase::new(r#"
from typing import Callable, Iterator
from asyncio import run, create_task, sleep, Task
phase: int = 0
resume: bool = False
finish: bool = False
def make(owner: list[Task[int]]) -> Callable[[], int]:
    return lambda: len(owner)
def callee(owner: list[Task[int]]) -> Callable[[None], int]:
    return lambda ignored: len(owner)
def callbacks(owner: list[Task[int]]) -> Iterator[Callable[[], int]]:
    yield make(owner)
def use(callback: Callable[[], int], ignored: None) -> int:
    return callback()
async def worker(owner: list[Task[int]], mode: int) -> int:
    global phase
    async def pause() -> None:
        nonlocal owner
        global phase
        owner = []
        phase = 1
        while not resume:
            await sleep(0)
    result: int = 0
    if mode == 0:
        result = use(*callbacks(owner), ignored=await pause())
    elif mode == 1:
        result = use(**{"callback": make(owner)}, ignored=await pause())
    else:
        result = callee(owner)(await pause())
    phase = 2
    while not finish:
        await sleep(0)
    return result
async def main() -> None:
    global phase, resume, finish
    mode: int
    for mode in range(3):
        phase = 0
        resume = False
        finish = False
        items: list[Task[int]] = []
        child: Task[int] = create_task(worker(items, mode))
        while phase < 1:
            await sleep(0)
        try:
            items.append(child)
            print("cycle accepted", mode)
        except ValueError:
            print("retained", mode)
        resume = True
        while phase < 2:
            await sleep(0)
        items.append(child)
        print("pending released", mode)
        finish = True
        print("result", await child)
run(main())
"#).assert_stdout("retained 0\npending released 0\nresult 0\nretained 1\npending released 1\nresult 0\nretained 2\npending released 2\nresult 0\n");
}

#[test]
fn container_literal_prefix_values_remain_traced_across_later_awaits() {
    GraphCase::new(
        r#"
from typing import Callable
from asyncio import run, create_task, sleep, Task
def make(owner: list[Task[int]]) -> Callable[[], int]:
    return lambda: len(owner)
async def worker(owner: list[Task[int]], mode: int) -> int:
    async def pause() -> None:
        nonlocal owner
        owner = []
        await sleep(0)
    if mode == 0:
        values: list[Callable[[], int] | None] = [make(owner), await pause()]
        callback: Callable[[], int] | None = values[0]
        if callback is not None:
            return callback()
    elif mode == 1:
        pair: tuple[Callable[[], int], None] = (make(owner), await pause())
        return pair[0]()
    else:
        mapping: dict[int, Callable[[], int] | None] = {0: make(owner), 1: await pause()}
        selected: Callable[[], int] | None = mapping[0]
        if selected is not None:
            return selected()
    return -1
async def main() -> None:
    mode: int
    for mode in range(3):
        items: list[Task[int]] = []
        child: Task[int] = create_task(worker(items, mode))
        await sleep(0)
        try:
            items.append(child)
            print("accepted")
        except ValueError:
            print("retained", mode)
        print(await child)
        items.append(child)
        print("released", len(items))
run(main())
"#,
    )
    .assert_stdout(
        "retained 0\n0\nreleased 1\nretained 1\n0\nreleased 1\nretained 2\n0\nreleased 1\n",
    );
}

#[test]
fn comprehension_accumulators_and_yielded_targets_keep_their_actual_values() {
    GraphCase::new(
        r#"
from typing import Callable, Iterator
from asyncio import run, create_task, sleep, Task
def make(owner: list[Task[int]]) -> Callable[[], int]:
    return lambda: len(owner)
async def accumulated(owner: list[Task[int]]) -> int:
    index: int
    async def element(index: int) -> Callable[[], int]:
        nonlocal owner
        if index == 1:
            owner = []
            await sleep(0)
        return make(owner)
    values: list[Callable[[], int]] = [await element(index) for index in range(2)]
    return values[0]()
def source(owner: list[Task[int]]) -> Iterator[list[Task[int]]]:
    def clear() -> None:
        nonlocal owner
        owner = []
    yield (owner, clear())[0]
async def target(owner: list[Task[int]]) -> int:
    item: list[Task[int]]
    async def pause() -> int:
        nonlocal owner
        owner = []
        await sleep(0)
        return 1
    values: list[int] = [await pause() for item in source(owner)]
    return len(values)
async def main() -> None:
    items: list[Task[int]] = []
    child: Task[int] = create_task(accumulated(items))
    await sleep(0)
    try:
        items.append(child)
    except ValueError:
        print("accumulator retained")
    print(await child)
    items.append(child)
    print("accumulator released")
    items = []
    child = create_task(target(items))
    await sleep(0)
    try:
        items.append(child)
    except ValueError:
        print("target retained")
    print(await child)
    items.append(child)
    print("target released")
run(main())
"#,
    )
    .assert_stdout(
        "accumulator retained\n0\naccumulator released\ntarget retained\n1\ntarget released\n",
    );
}

#[test]
fn iterator_source_leases_end_when_the_loop_finishes_before_the_next_await() {
    GraphCase::new(
        r#"
from asyncio import run, create_task, sleep, Task, CancelledError
ready: bool = False
async def completed() -> int:
    return 1
async def worker(owner: list[Task[int]]) -> int:
    global ready
    item: Task[int]
    for item in owner:
        owner = []
        await sleep(0)
    ready = True
    await sleep(100)
    return 0
async def main() -> None:
    done: Task[int] = create_task(completed())
    await done
    items: list[Task[int]] = [done]
    child: Task[int] = create_task(worker(items))
    await sleep(0)
    try:
        items.append(child)
    except ValueError:
        print("iterator retained")
    while not ready:
        await sleep(0)
    items.append(child)
    print("iterator released")
    child.cancel()
    try:
        await child
    except CancelledError:
        print("cancelled")
run(main())
"#,
    )
    .assert_stdout("iterator retained\niterator released\ncancelled\n");
}

#[test]
fn callable_traces_reject_real_cycles_and_allow_independent_functions() {
    GraphCase::new(
        r#"
from typing import Callable

def check() -> None:
    items: list[Callable[[], int]] = []
    independent: Callable[[], int] = lambda: 7
    items.append(independent)
    reader: Callable[[], int] = lambda: len(items)
    try:
        items.append(reader)
    except ValueError:
        print("cycle rejected")
    print(len(items), items[0]())

check()
"#,
    )
    .assert_stdout("cycle rejected\n1 7\n");
}

#[test]
fn generator_parameters_are_traced_before_start_and_current_values_replace_old_edges() {
    GraphCase::new(
        r#"
from typing import Iterator

class Box:
    stream: Iterator[int] | None = None

def values(owner: Box | None) -> Iterator[int]:
    local: Box | None = owner
    owner = None
    yield 1
    local = None
    yield 2

box: Box = Box()
stream: Iterator[int] = values(box)
try:
    box.stream = stream
except ValueError:
    print("parameter cycle")
print(next(stream))
try:
    box.stream = stream
except ValueError:
    print("local cycle")
print(next(stream))
box.stream = stream
print("cleared values")
stream.close()
"#,
    )
    .assert_stdout("parameter cycle\n1\nlocal cycle\n2\ncleared values\n");
}

#[test]
fn yield_from_tracks_its_hidden_delegate_and_iterators_retain_their_sources() {
    GraphCase::new(
        r#"
from typing import Iterator

class Box:
    stream: Iterator[int] | None = None

box: Box = Box()
def child(owner: Box) -> Iterator[int]:
    yield 1
def parent() -> Iterator[int]:
    yield from child(box)

stream: Iterator[int] = parent()
print(next(stream))
try:
    box.stream = stream
except ValueError:
    print("delegate cycle")
stream.close()

class Node:
    streams: list[Iterator[Node]]
    def __init__(self) -> None:
        self.streams = []

node: Node = Node()
iterator: Iterator[Node] = iter([node])
try:
    node.streams.append(iterator)
except ValueError:
    print("iterator cycle")
"#,
    )
    .assert_stdout("1\ndelegate cycle\niterator cycle\n");
}

#[test]
fn pending_tasks_trace_captured_parameters_and_drop_finished_await_edges() {
    GraphCase::new(
        r#"
from asyncio import run, create_task, sleep, Task, CancelledError

class Box:
    pending: Task[None] | None = None

ready: bool = False
async def child(owner: Box) -> Box:
    await sleep(0)
    return owner

async def worker(job: Task[Box] | None, owner: Box | None) -> None:
    global ready
    if job is not None:
        await job
    job = None
    owner = None
    ready = True
    await sleep(100)

async def main() -> None:
    box: Box = Box()
    job: Task[Box] = create_task(child(box))
    pending: Task[None] = create_task(worker(job, box))
    try:
        box.pending = pending
    except ValueError:
        print("pending cycle")
    while not ready:
        await sleep(0)
    box.pending = pending
    print("finished await cleared")
    pending.cancel()
    try:
        await pending
    except CancelledError:
        print("cancelled")

run(main())
"#,
    )
    .assert_stdout("pending cycle\nfinished await cleared\ncancelled\n");
}

impl GraphCase {
    fn new(program: &str) -> Self {
        let directory = loop {
            let id = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let candidate =
                std::env::temp_dir().join(format!("pyrustc graph {} {id}", std::process::id()));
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
            "graph compilation failed for {}\n{}",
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
            "graph program failed for {}\n{}",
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

impl Drop for GraphCase {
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
                "graph process exceeded its deadline\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
