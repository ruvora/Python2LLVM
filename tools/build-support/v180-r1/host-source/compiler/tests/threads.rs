#![feature(rustc_private)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_CASE: AtomicU64 = AtomicU64::new(0);

struct NativeCase {
    root: PathBuf,
    input: PathBuf,
}

impl NativeCase {
    fn new(source: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pyrustc-threads-{}-{}",
            std::process::id(),
            NEXT_CASE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let input = root.join("main.py");
        fs::write(&input, source).unwrap();
        Self { root, input }
    }
    fn output(&self) -> String {
        let executable = self.root.join("program.exe");
        let compiler = Command::new(env!("CARGO_BIN_EXE_pyrustc"))
            .arg("build")
            .arg(&self.input)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            compiler.status.success(),
            "{}",
            String::from_utf8_lossy(&compiler.stderr)
        );
        let output = Command::new(executable).env("PATH", "").output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n")
    }
}
impl Drop for NativeCase {
    fn drop(&mut self) {
        if !std::thread::panicking() && self.root.parent() == Some(std::env::temp_dir().as_path()) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn named_workers_share_lists_and_cache_join_results() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\ndef worker(values: list[int], value: int) -> int:\n    values.append(value)\n    return len(values)\nvalues: list[int] = []\nthread: Thread[int] = spawn(worker, values, 7)\nprint(thread.join(), thread.join(), values)\n",
    );
    assert_eq!(case.output(), "1 1 [7]\n");
}

#[test]
fn queues_coordinate_bounded_producers_and_report_close() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread, Queue\ndef producer(queue: Queue[int]) -> None:\n    queue.send(1)\n    queue.send(2)\n    queue.send(3)\n    queue.close()\nqueue: Queue[int] = Queue(1)\nthread: Thread[None] = spawn(producer, queue)\nprint(queue.recv(), queue.recv(), queue.recv())\nthread.join()\ntry:\n    queue.recv()\nexcept RuntimeError as error:\n    print(error)\n",
    );
    assert_eq!(case.output(), "1 2 3\nqueue is closed\n");
}

#[test]
fn worker_language_errors_propagate_through_join() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\ndef worker() -> int:\n    value: int = 9223372036854775807\n    return value + 1\nthread: Thread[int] = spawn(worker)\ntry:\n    thread.join()\nexcept OverflowError:\n    print('overflow')\ntry:\n    thread.join()\nexcept OverflowError:\n    print('cached overflow')\n",
    );
    assert_eq!(case.output(), "overflow\ncached overflow\n");
}

#[test]
fn thread_exception_state_is_isolated_from_the_parent() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\ndef worker() -> str:\n    try:\n        raise\n    except RuntimeError:\n        return 'isolated'\ntry:\n    raise ValueError('parent')\nexcept ValueError:\n    thread: Thread[str] = spawn(worker)\n    print(thread.join())\n",
    );
    assert_eq!(case.output(), "isolated\n");
}

#[test]
fn unrelated_local_coroutine_globals_do_not_make_workers_non_send() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\nfrom collections.abc import Coroutine\nasync def unused() -> int:\n    return 4\npending: Coroutine[None, None, int] = unused()\ndef worker() -> int:\n    return 9\nthread: Thread[int] = spawn(worker)\nprint(thread.join())\n",
    );
    assert_eq!(case.output(), "9\n");
}

#[test]
fn mutable_defaults_are_shared_across_worker_contexts() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\ndef worker(values: list[int] = []) -> int:\n    values.append(1)\n    return len(values)\nfirst: Thread[int] = spawn(worker)\nprint(first.join())\nsecond: Thread[int] = spawn(worker)\nprint(second.join())\n",
    );
    assert_eq!(case.output(), "1\n2\n");
}

#[test]
fn worker_globals_can_be_rebound_and_remain_shared() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\nvalue: int = 1\ndef worker() -> int:\n    global value\n    value = 9\n    return value\nthread: Thread[int] = spawn(worker)\nprint(thread.join(), value)\n",
    );
    assert_eq!(case.output(), "9 9\n");
}

#[test]
fn late_function_definition_flags_stay_shared_with_the_worker() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread, Queue\nstarted: Queue[None] = Queue()\nproceed: Queue[None] = Queue()\ndef worker() -> int:\n    try:\n        helper()\n    except NameError:\n        started.send(None)\n    proceed.recv()\n    return helper()\nthread: Thread[int] = spawn(worker)\nstarted.recv()\ndef helper() -> int:\n    return 11\nproceed.send(None)\nprint(thread.join())\n",
    );
    assert_eq!(case.output(), "11\n");
}

#[test]
fn spawn_preserves_keyword_expression_order_and_parameter_binding() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\nevents: list[int] = []\ndef mark(value: int) -> int:\n    events.append(value)\n    return value\ndef worker(first: int, second: int) -> int:\n    return first * 10 + second\nthread: Thread[int] = spawn(worker, second=mark(2), first=mark(1))\nprint(thread.join(), events)\n",
    );
    assert_eq!(case.output(), "12 [2, 1]\n");
}

#[test]
fn worker_callee_is_checked_before_argument_side_effects() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\nevents: list[int] = []\ndef mark() -> int:\n    events.append(1)\n    return 1\ntry:\n    thread: Thread[int] = spawn(worker, mark())\nexcept NameError:\n    print(events)\ndef worker(value: int) -> int:\n    return value\n",
    );
    assert_eq!(case.output(), "[]\n");
}

#[test]
fn returned_lambda_workers_observe_late_bound_shared_cells() {
    let case = NativeCase::new(
        "from collections.abc import Callable\nfrom pyrustc.concurrent import spawn, Thread\ndef make() -> Callable[[int], int]:\n    value: int = 1\n    operation: Callable[[int], int] = lambda amount: value + amount\n    value = 9\n    return operation\noperation: Callable[[int], int] = make()\nworker: Thread[int] = spawn(operation, 3)\nprint(operation(2), worker.join())\n",
    );
    assert_eq!(case.output(), "11 12\n");
}

#[test]
fn inline_lambda_workers_use_the_explicit_thread_result_context() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\nvalue: int = 5\nthread: Thread[int] = spawn(lambda amount: value + amount, 3)\nprint(thread.join())\n",
    );
    assert_eq!(case.output(), "8\n");
}

#[test]
fn named_function_values_receive_thread_adapters() {
    let case = NativeCase::new(
        "from collections.abc import Callable\nfrom pyrustc.concurrent import spawn, Thread\nvalue: int = 5\ndef helper(amount: int = 2) -> int:\n    return value + amount\ndef worker(amount: int) -> int:\n    return helper() + amount\noperation: Callable[[int], int] = worker\nthread: Thread[int] = spawn(operation, 3)\nprint(thread.join())\n",
    );
    assert_eq!(case.output(), "10\n");
}

#[test]
fn lambda_workers_capture_only_referenced_local_and_global_state() {
    let case = NativeCase::new(
        "from collections.abc import Callable\nfrom typing import Coroutine\nfrom pyrustc.concurrent import spawn, Thread\nasync def sleeping() -> int:\n    return 7\ndef helper(amount: int = 2) -> int:\n    return amount\ndef make() -> Callable[[], int]:\n    pending: Coroutine[int] = sleeping()\n    value: int = 4\n    operation: Callable[[], int] = lambda: value + helper()\n    return operation\noperation: Callable[[], int] = make()\nthread: Thread[int] = spawn(operation)\nprint(thread.join())\n",
    );
    assert_eq!(case.output(), "6\n");
}

#[test]
fn local_only_lambda_rejects_transfer_before_argument_side_effects() {
    let case = NativeCase::new(
        "from collections.abc import Callable\nfrom typing import Coroutine\nfrom pyrustc.concurrent import spawn, Thread\nasync def sleeping() -> int:\n    return 7\nseen: list[int] = []\ndef mark() -> int:\n    seen.append(1)\n    return 1\ndef make() -> Callable[[int], bool]:\n    pending: Coroutine[int] = sleeping()\n    operation: Callable[[int], bool] = lambda ignored: pending is pending\n    return operation\noperation: Callable[[int], bool] = make()\nprint(operation(0))\ntry:\n    thread: Thread[bool] = spawn(operation, mark())\nexcept TypeError as error:\n    print(str(error), seen)\n",
    );
    assert_eq!(
        case.output(),
        "True\nfunction captures values that cannot cross a native thread boundary []\n"
    );
}

#[test]
fn rejected_function_transfer_preserves_the_original_source_location() {
    let case = NativeCase::new(
        "from collections.abc import Callable\nfrom typing import Coroutine\nfrom pyrustc.concurrent import spawn, Thread\nasync def sleeping() -> int:\n    return 7\ndef make() -> Callable[[], bool]:\n    pending: Coroutine[int] = sleeping()\n    return lambda: pending is pending\noperation: Callable[[], bool] = make()\nthread: Thread[bool] = spawn(operation)\n",
    );
    let executable = case.root.join("program.exe");
    let compiler = Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("build")
        .arg(&case.input)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        compiler.status.success(),
        "{}",
        String::from_utf8_lossy(&compiler.stderr)
    );
    let output = Command::new(executable).env("PATH", "").output().unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("main.py"), "{error}");
    assert!(error.contains("line 10, in spawn"), "{error}");
    assert!(error.contains("TypeError: function captures"), "{error}");
}

#[test]
fn worker_generator_cleanup_runs_while_its_context_is_alive() {
    let case = NativeCase::new(
        "from typing import Iterator\nfrom pyrustc.concurrent import spawn, Thread\nevents: list[int] = []\ndef values() -> Iterator[int]:\n    try:\n        yield 1\n    finally:\n        events.append(2)\ndef worker() -> int:\n    generator: Iterator[int] = values()\n    return next(generator)\nthread: Thread[int] = spawn(worker)\nprint(thread.join(), events)\n",
    );
    assert_eq!(case.output(), "1 [2]\n");
}

#[test]
fn exception_payloads_are_checked_in_arguments_containers_and_queue_sends() {
    let case = NativeCase::new(
        "from typing import Callable\nfrom pyrustc.concurrent import spawn, Thread, Queue\ncallback: Callable[[], int] = lambda: 7\nerror: Exception = StopIteration(callback)\ndef worker(value: Exception) -> str:\n    return str(value)\ntry:\n    thread: Thread[str] = spawn(worker, error)\nexcept TypeError:\n    print('argument rejected')\nerrors: list[Exception] = [error]\ndef read() -> int:\n    return len(errors)\ntry:\n    reader: Thread[int] = spawn(read)\nexcept TypeError:\n    print('container rejected')\nqueue: Queue[Exception] = Queue()\ntry:\n    queue.send(error)\nexcept TypeError:\n    print('queue rejected')\n",
    );
    assert_eq!(
        case.output(),
        "argument rejected\ncontainer rejected\nqueue rejected\n"
    );
}

#[test]
fn local_exception_captures_stay_valid_until_the_actual_transfer() {
    let case = NativeCase::new(
        "from typing import Callable\nfrom pyrustc.concurrent import spawn, Thread\ndef make() -> Callable[[], str]:\n    value: Exception = ValueError('safe')\n    operation: Callable[[], str] = lambda: str(value)\n    callback: Callable[[], int] = lambda: 7\n    value = StopIteration(callback)\n    return operation\noperation: Callable[[], str] = make()\nprint(operation() == '<function>')\ntry:\n    thread: Thread[str] = spawn(operation)\nexcept TypeError:\n    print('capture rejected')\n",
    );
    assert_eq!(case.output(), "True\ncapture rejected\n");
}

#[test]
fn shared_global_slots_validate_later_writes_and_worker_results() {
    let case = NativeCase::new(
        "from typing import Callable\nfrom pyrustc.concurrent import spawn, Thread, Queue\nshared: Exception = ValueError('safe')\ndef reader(ready: Queue[int], proceed: Queue[int]) -> str:\n    ready.send(1)\n    proceed.recv()\n    return str(shared)\nready: Queue[int] = Queue()\nproceed: Queue[int] = Queue()\nthread: Thread[str] = spawn(reader, ready, proceed)\nready.recv()\ncallback: Callable[[], int] = lambda: 7\ntry:\n    shared = StopIteration(callback)\nexcept TypeError:\n    print('write rejected')\nproceed.send(1)\nprint(thread.join())\ndef invalid_result() -> Exception:\n    local: Callable[[], int] = lambda: 1\n    return StopIteration(local)\nfailed: Thread[Exception] = spawn(invalid_result)\ntry:\n    print(failed.join())\nexcept TypeError:\n    print('result rejected')\n",
    );
    assert_eq!(case.output(), "write rejected\nsafe\nresult rejected\n");
}

#[test]
fn named_worker_variadics_keywords_defaults_and_tuple_unpacking_share_the_call_binder() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\ndef worker(first: int, *values: int, scale: int = 2, **options: int) -> int:\n    return first + sum(values) * scale + options.get('extra', 0)\narguments: tuple[int, int, int] = (1, 2, 3)\nthread: Thread[int] = spawn(worker, *arguments, extra=4)\nprint(thread.join())\n",
    );
    assert_eq!(case.output(), "15\n");
}

#[test]
fn class_workers_share_data_and_capture_virtual_method_and_protocol_effects() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\nfrom typing import Coroutine\nasync def sleeping() -> int:\n    return 1\npending: Coroutine[int] = sleeping()\noffset: int = 4\nclass Counter:\n    value: int = 1\n    def add(self, amount: int = 2) -> int:\n        self.value += amount\n        return self.value + offset\n    def __str__(self) -> str:\n        return str(self.value + offset)\nclass Child(Counter):\n    def add(self, amount: int = 3) -> int:\n        return super().add(amount) + 1\ndef worker(item: Counter) -> int:\n    print(item)\n    return item.add()\nitem: Counter = Child()\nthread: Thread[int] = spawn(worker, item)\nprint(thread.join(), item.value)\n",
    );
    assert_eq!(case.output(), "5\n9 4\n");
}

#[test]
fn classes_created_in_workers_keep_protocols_valid_after_join() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\noffset: int = 2\nclass Value:\n    current: int = 0\n    def __str__(self) -> str:\n        return str(self.current + offset)\ndef worker() -> Value:\n    item: Value = Value()\n    item.current = 7\n    return item\nthread: Thread[Value] = spawn(worker)\nitem: Value = thread.join()\nprint(item, item.current)\n",
    );
    assert_eq!(case.output(), "9 7\n");
}

#[test]
fn dynamic_worker_packs_are_projected_to_safe_parameters_before_transfer() {
    let case = NativeCase::new(
        "from typing import Callable\nfrom pyrustc.concurrent import spawn, Thread\ndef worker(value: int) -> int:\n    return value + 1\ncallback: Callable[[], int] = lambda: 1\narguments: list[int | Callable[[], int]] = [3]\nthread: Thread[int] = spawn(worker, *arguments)\nprint(thread.join())\nkeywords: dict[str, int | Callable[[], int]] = {'value': 5}\nother: Thread[int] = spawn(worker, **keywords)\nprint(other.join())\narguments = [callback]\ntry:\n    invalid: Thread[int] = spawn(worker, *arguments)\nexcept TypeError:\n    print('argument rejected')\ndef empty() -> int:\n    return 1\ntry:\n    zero: Thread[int] = spawn(empty, **keywords)\nexcept TypeError:\n    print('extra rejected')\n",
    );
    assert_eq!(case.output(), "4\n6\nargument rejected\nextra rejected\n");
}

#[test]
fn custom_exception_types_and_matching_survive_worker_error_transfer() {
    let case = NativeCase::new(
        "from pyrustc.concurrent import spawn, Thread\nclass WorkerError(ValueError):\n    pass\ndef worker() -> int:\n    raise WorkerError('worker')\nthread: Thread[int] = spawn(worker)\ntry:\n    print(thread.join())\nexcept WorkerError as error:\n    print(type(error).__name__, str(error), isinstance(error, ValueError))\n",
    );
    assert_eq!(case.output(), "WorkerError worker True\n");
}

#[test]
fn definition_flags_preserve_argument_order_and_repeated_source_definitions() {
    let case = NativeCase::new(
        "events: list[int] = []\ndef mark() -> int:\n    events.append(1)\n    return 3\ntry:\n    before: int = helper(mark())\nexcept NameError:\n    print(events)\nindex: int\nfor index in range(3):\n    def helper(value: int) -> int:\n        return value + index\n    print(helper(mark()))\nprint(events)\n",
    );
    assert_eq!(case.output(), "[]\n3\n4\n5\n[1, 1, 1]\n");
}
