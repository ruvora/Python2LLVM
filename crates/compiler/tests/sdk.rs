#![feature(rustc_private)]

use pyrustc::sdk::Registry;
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture {
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "pyrustc-sdk-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors().nth(2)
            .unwrap()
            .to_path_buf();
        let mut metadata: Value =
            serde_json::from_str(include_str!("../../../examples/sdk/pyrustc-sdk.json")).unwrap();
        metadata["crates"][0]["manifest"] = Value::String(
            workspace
                .join("examples/sdk/Cargo.toml")
                .to_string_lossy()
                .into(),
        );
        metadata["modules"][0]["stub"] = Value::String(
            workspace
                .join("examples/sdk/python/pyrust_demo.pyi")
                .to_string_lossy()
                .into(),
        );
        fs::write(
            root.join("pyrustc-sdk.json"),
            serde_json::to_vec_pretty(&metadata).unwrap(),
        )
        .unwrap();
        Self { root }
    }
    fn run(&self, source: &str) -> String {
        let input = self.root.join("main.py");
        fs::write(&input, source).unwrap();
        let executable = self.root.join("program.exe");
        let compiled = Command::new(env!("CARGO_BIN_EXE_pyrustc"))
            .arg("build")
            .arg(input)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        let output = Command::new(executable)
            .env("PATH", "")
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH")
            .output()
            .unwrap();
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
impl Drop for Fixture {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn metadata_is_checked_against_real_python_interfaces() {
    let fixture = Fixture::new();
    let registry = Registry::load_project(&fixture.root).unwrap();
    assert_eq!(registry.types["pyrust_demo.Buffer"].methods.len(), 5);
    let mut metadata: Value =
        serde_json::from_slice(&fs::read(fixture.root.join("pyrustc-sdk.json")).unwrap()).unwrap();
    metadata["modules"][0]["functions"][1]["returns"] = Value::String("int".into());
    fs::write(
        fixture.root.join("pyrustc-sdk.json"),
        serde_json::to_vec(&metadata).unwrap(),
    )
    .unwrap();
    assert!(
        Registry::load_project(&fixture.root)
            .unwrap_err()
            .contains("signature disagrees")
    );
}

#[test]
fn linked_math_functions_and_errors_execute_without_python() {
    assert_eq!(Fixture::new().run("from pyrust_demo import hypot, checked_sqrt\nprint(hypot(3.0, 4.0), checked_sqrt(9.0))\ntry:\n    print(checked_sqrt(-1.0))\nexcept ValueError as error:\n    print(str(error))\n"),"5.0 3.0\nsqrt requires a nonnegative value\n");
}

#[test]
fn rust_owned_buffers_survive_retention_and_preserve_shared_identity() {
    assert_eq!(Fixture::new().run("import pyrust_demo as native\nfrom pyrust_demo import Buffer\nbuffer: Buffer = native.Buffer(2)\nbuffer.set(0, 3.0)\nnative.retain_buffer(buffer)\nalias: Buffer = native.retained_buffer()\nalias.set(1, 4.0)\nprint(buffer is alias, buffer.sum(), alias.values())\nnative.clear_retained()\nprint(buffer.get(-1), buffer.len())\n"),"True 7.0 [3.0, 4.0]\n4.0 2\n");
}

#[test]
fn callbacks_can_reenter_buffer_methods_and_propagate_python_errors() {
    assert_eq!(Fixture::new().run("from pyrust_demo import Buffer, buffer_from_list, map_buffer, apply\nshared: Buffer = buffer_from_list([1.0, 2.0])\ndef callback(value: float) -> float:\n    shared.set(0, value)\n    return value * 2.0\nresult: Buffer = map_buffer(shared, callback)\nprint(result.values(), shared.values())\ndef fail(value: float) -> float:\n    raise ValueError('callback error')\ntry:\n    print(apply(1.0, fail))\nexcept ValueError as error:\n    print(str(error))\n"),"[2.0, 4.0] [2.0, 2.0]\ncallback error\n");
}

#[test]
fn sdk_thread_callbacks_use_checked_adapters_and_local_callbacks_remain_local() {
    assert_eq!(Fixture::new().run("from pyrust_demo import apply, apply_threaded\nfrom typing import Coroutine\nasync def pending_value() -> int:\n    return 1\npending: Coroutine[int] = pending_value()\nprint(apply(2.0, lambda value: value if pending is pending else 0.0))\nprint(apply_threaded(3.0, lambda value: value + 1.0))\ntry:\n    print(apply_threaded(2.0, lambda value: value if pending is pending else 0.0))\nexcept TypeError as error:\n    print(str(error))\n"),"2.0\n4.0\nfunction captures values that cannot cross a native thread boundary\n");
}

#[test]
fn sdk_handles_cross_worker_and_queue_boundaries() {
    assert_eq!(Fixture::new().run("from pyrust_demo import Buffer\nfrom pyrustc.concurrent import spawn, Thread, Queue\ndef worker(buffer: Buffer, output: Queue[Buffer]) -> float:\n    buffer.set(0, 8.0)\n    output.send(buffer)\n    return buffer.sum()\nbuffer: Buffer = Buffer(1)\noutput: Queue[Buffer] = Queue()\nthread: Thread[float] = spawn(worker, buffer, output)\nalias: Buffer = output.recv()\nprint(thread.join(), buffer is alias, buffer.get(0))\n"),"8.0 True 8.0\n");
}

#[test]
fn sdk_function_and_bound_method_values_are_callable_and_sendable() {
    assert_eq!(Fixture::new().run("from collections.abc import Callable\nfrom pyrust_demo import hypot, Buffer\nfrom pyrustc.concurrent import spawn, Thread\noperation: Callable[[float, float], float] = hypot\nthread: Thread[float] = spawn(operation, 3.0, 4.0)\nbuffer: Buffer = Buffer(1)\nbuffer.set(0, 2.0)\nread: Callable[[], float] = buffer.sum\nreader: Thread[float] = spawn(read)\nprint(thread.join(), reader.join())\n"),"5.0 2.0\n");
}

#[test]
fn sdk_modules_preserve_dotted_imports_aliases_and_original_error_locations() {
    let fixture = Fixture::new();
    let mut metadata: Value =
        serde_json::from_slice(&fs::read(fixture.root.join("pyrustc-sdk.json")).unwrap()).unwrap();
    metadata["modules"][0]["name"] = Value::String("example.native".into());
    fs::write(
        fixture.root.join("pyrustc-sdk.json"),
        serde_json::to_vec(&metadata).unwrap(),
    )
    .unwrap();
    assert_eq!(fixture.run("import example.native\nfrom example.native import Buffer as Shared\nbuffer: Shared = example.native.Buffer(1)\nprint(example.native.hypot(3.0, 4.0), buffer.len())\n"),"5.0 1\n");
    let input = fixture.root.join("error.py");
    fs::write(
        &input,
        "from example.native import checked_sqrt\nprint(checked_sqrt(-1.0))\n",
    )
    .unwrap();
    let executable = fixture.root.join("error.exe");
    let compiled = Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("build")
        .arg(input)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let output = Command::new(executable).env("PATH", "").output().unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("error.py")
            && error.contains("line 2")
            && error.contains("example.native.checked_sqrt"),
        "{error}"
    );
}

#[test]
fn native_float_results_create_fresh_nan_identity_and_buffer_reads_preserve_aliases() {
    let fixture = Fixture::new();
    assert_eq!(fixture.run("from pyrust_demo import checked_sqrt, buffer_from_list, Buffer\noriginal: float = float('nan')\nfirst: float = checked_sqrt(original)\nsecond: float = checked_sqrt(original)\nvalues: dict[float, int] = {first: 1, second: 2}\nbuffer: Buffer = buffer_from_list([first])\nalias: float = buffer.get(0)\nvalues[alias] = 3\nprint(len(values), values[first], values[second])\n"),"2 3 2\n");
}

#[test]
fn real_rust_generics_are_monomorphized_from_checked_sdk_signatures() {
    let fixture = Fixture::new();
    assert_eq!(fixture.run("from pyrust_demo import maximum_int, maximum_float, Buffer\ndef keep[T](value: T) -> T:\n    return value\nbuffer: Buffer = Buffer(1)\nalias: Buffer = keep(buffer)\nalias.set(0, float(maximum_int(2, 5)))\nprint(maximum_float(3.0, 4.0), buffer.sum(), buffer is alias)\noriginal: float = float('nan')\nselected: float = maximum_float(original, 1.0)\nvalues: dict[float, int] = {original: 1}\nvalues[selected] = 2\nprint(len(values), values[original])\n"),"4.0 5.0 True\n1 2\n");
}
