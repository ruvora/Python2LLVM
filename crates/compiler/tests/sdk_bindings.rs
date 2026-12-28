#![feature(rustc_private)]
//! SDK canonical names must preserve normal Python binding and identity rules.
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture {
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "pyrustc-sdk-bindings-{}-{}",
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
        metadata["crates"][0]["manifest"] = workspace
            .join("examples/sdk/Cargo.toml")
            .to_string_lossy()
            .to_string()
            .into();
        metadata["modules"][0]["stub"] = workspace
            .join("examples/sdk/python/pyrust_demo.pyi")
            .to_string_lossy()
            .to_string()
            .into();
        fs::write(
            root.join("pyrustc-sdk.json"),
            serde_json::to_vec_pretty(&metadata).unwrap(),
        )
        .unwrap();
        Self { root }
    }

    fn both(&self, source: &str, expected: &str) {
        let input = self.root.join("main.py");
        fs::write(&input, source).unwrap();
        // The real loader preserves local names even when they look like its
        // generated SDK symbols. Exercise this path, rather than an AST fake.
        pyrustc::modules::load_project(&input)
            .unwrap()
            .analyze()
            .unwrap_or_else(|diagnostics| panic!("{diagnostics:?}"));
        for optimized in [false, true] {
            let stem = if optimized { "optimized" } else { "debug" };
            let executable = self.root.join(if cfg!(windows) {
                format!("{stem}.exe")
            } else {
                stem.into()
            });
            let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
            command.arg("build").arg(&input).arg("-o").arg(&executable);
            if optimized {
                command.arg("-O");
            }
            let built = command.output().unwrap();
            assert!(
                built.status.success(),
                "{}",
                String::from_utf8_lossy(&built.stderr)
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
            assert_eq!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .replace("\r\n", "\n"),
                expected
            );
        }
    }
}

#[test]
fn sdk_function_calls_respect_parameter_local_nested_and_module_bindings() {
    Fixture::new().both(
        r#"
from typing import Callable
from pyrust_demo import hypot

def add(left: float, right: float) -> float:
    return left + right
def parameter(_pyrust_sdk_pyrust_demo_hypot: Callable[[float, float], float]) -> float:
    return _pyrust_sdk_pyrust_demo_hypot(3.0, 4.0)
def local() -> float:
    _pyrust_sdk_pyrust_demo_hypot: Callable[[float, float], float] = add
    return _pyrust_sdk_pyrust_demo_hypot(6.0, 8.0)
def nested() -> float:
    def _pyrust_sdk_pyrust_demo_hypot(left: float, right: float) -> float:
        return left - right
    return _pyrust_sdk_pyrust_demo_hypot(6.0, 8.0)
def _pyrust_sdk_pyrust_demo_hypot(left: float, right: float) -> float:
    return left * right
print(parameter(add), local(), nested(), _pyrust_sdk_pyrust_demo_hypot(3.0, 4.0), hypot(3.0, 4.0))
"#,
        "7.0 14.0 -2.0 12.0 5.0\n",
    );
}

#[test]
fn sdk_function_values_preserve_shadowing_and_python_callable_identity() {
    Fixture::new().both(
        r#"
from typing import Callable
from pyrust_demo import hypot

def add(left: float, right: float) -> float:
    return left + right
def selected(_pyrust_sdk_pyrust_demo_hypot: Callable[[float, float], float]) -> float:
    alias: Callable[[float, float], float] = _pyrust_sdk_pyrust_demo_hypot
    print(alias is _pyrust_sdk_pyrust_demo_hypot)
    return alias(3.0, 4.0)
def captured() -> Callable[[float, float], float]:
    _pyrust_sdk_pyrust_demo_hypot: Callable[[float, float], float] = add
    def keep(left: float, right: float) -> float:
        alias: Callable[[float, float], float] = _pyrust_sdk_pyrust_demo_hypot
        return alias(left, right)
    return keep
_pyrust_sdk_pyrust_demo_hypot: Callable[[float, float], float] = add
operation: Callable[[float, float], float] = _pyrust_sdk_pyrust_demo_hypot
print(selected(add), captured()(6.0, 8.0), operation(2.0, 3.0), hypot(3.0, 4.0))
"#,
        "True\n7.0 14.0 5.0 5.0\n",
    );
}

#[test]
fn sdk_constructor_calls_and_values_respect_python_parameters_and_locals() {
    Fixture::new().both(
        r#"
from typing import Callable
from pyrust_demo import Buffer

def make(length: int) -> Buffer:
    return Buffer(length + 2)
def construct(_pyrust_sdk_pyrust_demo_Buffer: Callable[[int], Buffer]) -> int:
    return _pyrust_sdk_pyrust_demo_Buffer(3).len()
def selected(_pyrust_sdk_pyrust_demo_Buffer: Callable[[int], Buffer]) -> int:
    alias: Callable[[int], Buffer] = _pyrust_sdk_pyrust_demo_Buffer
    print(alias is _pyrust_sdk_pyrust_demo_Buffer)
    return alias(4).len()
def local() -> int:
    _pyrust_sdk_pyrust_demo_Buffer: Callable[[int], Buffer] = make
    alias: Callable[[int], Buffer] = _pyrust_sdk_pyrust_demo_Buffer
    return alias(5).len()
print(construct(make), selected(make), local(), Buffer(1).len())
"#,
        "True\n5 6 7 1\n",
    );
}
