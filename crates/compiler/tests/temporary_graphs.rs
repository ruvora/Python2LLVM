#![feature(rustc_private)]

use std::{
    fs,
    io::Read,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
const PREFIX: &str = r#"
from typing import Callable, Iterator
from asyncio import run, create_task, sleep, Task
phase: int = 0
resume: bool = False
finish: bool = False

def make(owner: list[Task[int]]) -> Callable[[], int]:
    return lambda: len(owner)
def use(callback: Callable[[], int], ignored: None) -> int:
    return callback()
def use_list(entries: list[Callable[[], int] | None]) -> int:
    callback: Callable[[], int] | None = entries[0]
    if callback is None:
        return -1
    return callback()
def use_tuple(entries: tuple[Callable[[], int], None]) -> int:
    return entries[0]()
def use_dict(entries: dict[str, Callable[[], int] | None]) -> int:
    callback: Callable[[], int] | None = entries["first"]
    if callback is None:
        return -1
    return callback()
def use_callbacks(entries: list[Callable[[], int]]) -> int:
    return entries[0]()
def source(owner: list[Task[int]]) -> Iterator[int]:
    yield 0
class Box:
    owner: list[Task[int]]
    def __init__(self, owner: list[Task[int]]) -> None:
        self.owner = owner
    def read(self, ignored: None) -> int:
        return len(self.owner)
def make_box(owner: list[Task[int]]) -> Box:
    return Box(owner)
"#;
const MAIN: &str = r#"
async def main() -> None:
    global resume
    items: list[Task[int]] = []
    child: Task[int] = create_task(worker(items))
    while phase < 1:
        await sleep(0)
    try:
        items.append(child)
        print("cycle accepted")
    except ValueError:
        print("cycle rejected")
    print("olditems", len(items))
    resume = True
    print("result", await child)
    items.append(child)
    print("released", len(items))
run(main())
"#;
const MAIN_PENDING_RELEASE: &str = r#"
async def main() -> None:
    global resume, finish
    items: list[Task[int]] = []
    child: Task[int] = create_task(worker(items))
    while phase < 1:
        await sleep(0)
    try:
        items.append(child)
        print("cycle accepted")
    except ValueError:
        print("cycle rejected")
    print("olditems", len(items))
    resume = True
    while phase < 2:
        await sleep(0)
    items.append(child)
    print("pending released", len(items))
    finish = True
    print("result", await child)
    items.append(child)
    print("completed released", len(items))
run(main())
"#;
fn pause(return_type: &str, result: &str) -> String {
    format!(
        r#"    async def pause() -> {return_type}:
        nonlocal owner
        global phase
        owner = []
        phase = 1
        while not resume:
            await sleep(0)
        return {result}
"#
    )
}
fn worker(
    expression: &str,
    return_type: &str,
    pause_result: &str,
    pending_release: bool,
) -> String {
    let mut result =
        String::from("async def worker(owner: list[Task[int]]) -> int:\n    ignored: int\n");
    result.push_str(&pause(return_type, pause_result));
    if pending_release {
        result.push_str("    global phase\n");
        result.push_str(&format!("    result: int = {expression}\n"));
        result.push_str(
            "    phase = 2\n    while not finish:\n        await sleep(0)\n    return result\n",
        );
    } else {
        result.push_str(&format!("    return {expression}\n"));
    }
    result
}
fn program(worker: &str, pending_release: bool) -> String {
    [
        PREFIX,
        worker,
        if pending_release {
            MAIN_PENDING_RELEASE
        } else {
            MAIN
        },
    ]
    .concat()
}
const EXPECTED: &str = "cycle rejected\nolditems 0\nresult 0\nreleased 1\n";
const EXPECTED_PENDING: &str =
    "cycle rejected\nolditems 0\npending released 1\nresult 0\ncompleted released 2\n";

struct Case {
    root: PathBuf,
    path: PathBuf,
}
impl Case {
    fn new(source: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pyrustc-temporary-graphs-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("main.py");
        fs::write(&path, source).unwrap();
        Self { root, path }
    }
    fn check(&self, expected: &str, optimized: bool) {
        let exe = self.root.join(if optimized {
            "optimized.exe"
        } else {
            "debug.exe"
        });
        let mut compiler = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        compiler.arg("build").arg(&self.path).arg("-o").arg(&exe);
        if optimized {
            compiler.arg("-O");
        }
        let built = deadline(compiler);
        assert!(
            built.status.success(),
            "{}\n{}",
            self.path.display(),
            String::from_utf8_lossy(&built.stderr)
        );
        let mut command = Command::new(exe);
        command
            .env("PATH", "")
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH");
        let result = deadline(command);
        assert!(
            result.status.success(),
            "{}\n{}",
            self.path.display(),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            result.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            String::from_utf8(result.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            expected
        );
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        if !std::thread::panicking() && self.root.parent() == Some(std::env::temp_dir().as_path()) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
fn deadline(mut command: Command) -> Output {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let output_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).unwrap();
        bytes
    });
    let error_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).unwrap();
        bytes
    });
    let stop = Instant::now() + Duration::from_secs(45);
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= stop {
            timed_out = true;
            let _ = child.kill();
            break child.wait().unwrap();
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    let output = Output {
        status,
        stdout: output_reader.join().unwrap(),
        stderr: error_reader.join().unwrap(),
    };
    assert!(
        !timed_out,
        "native graph process exceeded deadline:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn aggregate_literal_earlier_elements_keep_old_callback_edges_across_await() {
    for expression in [
        "use_list([make(owner), await pause()])",
        "use_tuple((make(owner), await pause()))",
        "use_dict({\"first\": make(owner), \"second\": await pause()})",
    ] {
        let case = Case::new(&program(&worker(expression, "None", "None", false), false));
        for optimized in [false, true] {
            case.check(EXPECTED, optimized);
        }
    }
}
#[test]
fn binary_left_operands_keep_their_old_container_edges_across_await() {
    for (expression, returns, value) in [
        (
            "use_callbacks([make(owner)] + await pause())",
            "list[Callable[[], int]]",
            "[]",
        ),
        ("use_callbacks([make(owner)] * await pause())", "int", "1"),
    ] {
        let case = Case::new(&program(&worker(expression, returns, value, false), false));
        for optimized in [false, true] {
            case.check(EXPECTED, optimized);
        }
    }
}
#[test]
fn class_call_receiver_temporary_keeps_its_old_field_edge_across_await() {
    let case = Case::new(&program(
        &worker("make_box(owner).read(await pause())", "None", "None", false),
        false,
    ));
    for optimized in [false, true] {
        case.check(EXPECTED, optimized);
    }
}
#[test]
fn hidden_for_iterator_keeps_its_old_source_after_all_named_values_are_rebound() {
    let body = r#"
async def worker(owner: list[Task[int]]) -> int:
    global phase
    bucket: list[Task[int]]
    for bucket in [owner]:
        owner = []
        bucket = []
        phase = 1
        while not resume:
            await sleep(0)
    return 0
"#;
    let case = Case::new(&program(body, false));
    for optimized in [false, true] {
        case.check(EXPECTED, optimized);
    }
}
#[test]
fn comprehension_iterator_keeps_its_old_generator_source_across_await() {
    let expression = "sum([await pause() for ignored in source(owner)])";
    let case = Case::new(&program(&worker(expression, "int", "0", false), false));
    for optimized in [false, true] {
        case.check(EXPECTED, optimized);
    }
}
#[test]
fn dropped_call_and_literal_temporaries_leave_no_stale_edges_while_task_is_pending() {
    for expression in [
        "use(make(owner), await pause())",
        "use_tuple((make(owner), await pause()))",
        "use_list([make(owner), await pause()])",
        "use_dict({\"first\": make(owner), \"second\": await pause()})",
    ] {
        let case = Case::new(&program(&worker(expression, "None", "None", true), true));
        for optimized in [false, true] {
            case.check(EXPECTED_PENDING, optimized);
        }
    }
}
#[test]
fn exhausted_for_and_comprehension_iterators_leave_no_stale_edges() {
    let body = r#"
async def worker(owner: list[Task[int]]) -> int:
    global phase
    bucket: list[Task[int]]
    for bucket in [owner]:
        owner = []
        bucket = []
        phase = 1
        while not resume:
            await sleep(0)
    phase = 2
    while not finish:
        await sleep(0)
    return 0
"#;
    for body in [
        body.to_owned(),
        worker(
            "sum([await pause() for ignored in source(owner)])",
            "int",
            "0",
            true,
        ),
    ] {
        let case = Case::new(&program(&body, true));
        for optimized in [false, true] {
            case.check(EXPECTED_PENDING, optimized);
        }
    }
}

#[test]
fn async_for_iterator_is_traced_during_the_body_and_released_before_later_awaits() {
    let body = r#"
from typing import Self
class AsyncSource:
    owner: list[Task[int]]
    done: bool = False
    def __init__(self, owner: list[Task[int]]) -> None:
        self.owner = owner
    def __aiter__(self) -> Self:
        return self
    async def __anext__(self) -> int:
        if self.done:
            raise StopAsyncIteration()
        self.done = True
        return 0
async def worker(owner: list[Task[int]]) -> int:
    global phase
    ignored: int
    async for ignored in AsyncSource(owner):
        owner = []
        phase = 1
        while not resume:
            await sleep(0)
    phase = 2
    while not finish:
        await sleep(0)
    return 0
"#;
    let case = Case::new(&program(body, true));
    for optimized in [false, true] {
        case.check(EXPECTED_PENDING, optimized);
    }
}

#[test]
fn sdk_keyword_argument_temporary_is_traced_until_the_native_call_completes() {
    let body = format!(
        r#"
import pyrust_demo
def make_float(owner: list[Task[int]]) -> Callable[[float], float]:
    return lambda value: len(owner) + value
async def worker(owner: list[Task[int]]) -> int:
{}    global phase
    result: int = int(pyrust_demo.apply(callback=make_float(owner), value=await pause())) - 1
    phase = 2
    while not finish:
        await sleep(0)
    return result
"#,
        pause("float", "1.0")
    );
    let case = Case::new(&program(&body, true));
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors().nth(2)
        .unwrap()
        .to_path_buf();
    let mut metadata: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/sdk/pyrustc-sdk.json")).unwrap();
    metadata["crates"][0]["manifest"] = serde_json::Value::String(
        workspace
            .join("examples/sdk/Cargo.toml")
            .to_string_lossy()
            .into(),
    );
    metadata["modules"][0]["stub"] = serde_json::Value::String(
        workspace
            .join("examples/sdk/python/pyrust_demo.pyi")
            .to_string_lossy()
            .into(),
    );
    fs::write(
        case.root.join("pyrustc-sdk.json"),
        serde_json::to_vec_pretty(&metadata).unwrap(),
    )
    .unwrap();
    for optimized in [false, true] {
        case.check(EXPECTED_PENDING, optimized);
    }
}

#[test]
fn asynchronous_thread_and_queue_calls_keep_their_actual_native_adapter_types() {
    let body = r#"
from pyrustc.concurrent import spawn, Thread, Queue
async def number() -> int:
    await sleep(0)
    return 3
async def main() -> None:
    zero: Callable[[], int] = lambda: 7
    first: Thread[int] = spawn(zero)
    one: Callable[[int], int] = lambda value: value + 1
    second: Thread[int] = spawn(one, await number())
    print(first.join(), second.join())
    queue: Queue[int | None] = Queue()
    queue.send(await number())
    print(queue.recv())
run(main())
"#;
    let case = Case::new(&[PREFIX, body].concat());
    for optimized in [false, true] {
        case.check("7 4\n3\n", optimized);
    }
}

#[test]
fn pending_return_and_error_outcomes_keep_rebound_values_during_finally_awaits() {
    let source = r#"
from asyncio import run, create_task, sleep, Task
phase: int = 0
resume: bool = False
class Node:
    pending: Task[Node] | None = None
async def returning(owner: Node | None) -> Node:
    global phase
    try:
        if owner is None:
            raise ValueError()
        return owner
    finally:
        owner = None
        phase = 1
        while not resume:
            await sleep(0)
async def raising(owner: Node | None) -> Node:
    global phase
    try:
        raise RuntimeError(owner)
    finally:
        owner = None
        phase = 1
        while not resume:
            await sleep(0)
async def main() -> None:
    global phase, resume
    mode: int
    for mode in range(2):
        phase = 0
        resume = False
        node: Node = Node()
        child: Task[Node]
        if mode == 0:
            child = create_task(returning(node))
        else:
            child = create_task(raising(node))
        while phase < 1:
            await sleep(0)
        try:
            node.pending = child
            print("cycle accepted", mode)
        except ValueError:
            print("outcome retained", mode)
        resume = True
        try:
            answer: Node = await child
            print("return identity", answer is node)
        except RuntimeError as error:
            print("error identity", error.args[0] is node)
run(main())
"#;
    let case = Case::new(source);
    for optimized in [false, true] {
        case.check(
            "outcome retained 0\nreturn identity True\noutcome retained 1\nerror identity True\n",
            optimized,
        );
    }
}

#[test]
fn hidden_async_manager_survives_body_and_exit_awaits_then_releases_its_owner() {
    let source = r#"
from asyncio import run, create_task, sleep, Task
from types import TracebackType
phase: int = 0
resume: bool = False
finish: bool = False
leave: bool = False
class Manager:
    owner: list[Task[int]]
    def __init__(self, owner: list[Task[int]]) -> None:
        self.owner = owner
    async def __aenter__(self) -> None:
        return None
    async def __aexit__(self, error_type: type[BaseException] | None, error: BaseException | None, traceback: TracebackType | None) -> bool:
        global phase
        phase = 2
        while not finish:
            await sleep(0)
        return False
async def worker(owner: list[Task[int]]) -> int:
    global phase
    manager: Manager | None = Manager(owner)
    if manager is not None:
        async with manager:
            manager = None
            owner = []
            phase = 1
            while not resume:
                await sleep(0)
    phase = 3
    while not leave:
        await sleep(0)
    return 0
async def main() -> None:
    global resume, finish, leave
    items: list[Task[int]] = []
    child: Task[int] = create_task(worker(items))
    while phase < 1:
        await sleep(0)
    try:
        items.append(child)
        print("body cycle accepted")
    except ValueError:
        print("body retained")
    resume = True
    while phase < 2:
        await sleep(0)
    try:
        items.append(child)
        print("exit cycle accepted")
    except ValueError:
        print("exit retained")
    finish = True
    while phase < 3:
        await sleep(0)
    items.append(child)
    print("pending released", len(items))
    leave = True
    print("result", await child)
    items.append(child)
    print("completed released", len(items))
run(main())
"#;
    let case = Case::new(source);
    for optimized in [false, true] {
        case.check(
            "body retained\nexit retained\npending released 1\nresult 0\ncompleted released 2\n",
            optimized,
        );
    }
}
