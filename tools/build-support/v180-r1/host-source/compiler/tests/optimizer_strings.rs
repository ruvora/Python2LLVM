#![feature(rustc_private)]
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Case {
    directory: PathBuf,
    input: PathBuf,
}
impl Case {
    fn new(source: &str) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "pyrustc-optimizer-strings-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let input = directory.join("main.py");
        fs::write(&input, source).unwrap();
        Self { directory, input }
    }
    fn check(&self, expected: &str, optimized: bool) {
        let executable = self.directory.join(if optimized {
            "optimized.exe"
        } else {
            "debug.exe"
        });
        let mut compiler = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        compiler
            .arg("build")
            .arg(&self.input)
            .arg("-o")
            .arg(&executable);
        if optimized {
            compiler.arg("-O");
        }
        let built = deadline(compiler);
        assert!(
            built.status.success(),
            "{}\n{}",
            self.input.display(),
            String::from_utf8_lossy(&built.stderr)
        );
        let mut command = Command::new(executable);
        command
            .env("PATH", "")
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH");
        let output = deadline(command);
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
impl Drop for Case {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.directory);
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
    let limit = Instant::now() + Duration::from_secs(45);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= limit {
            let _ = child.kill();
            panic!("native optimizer regression exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn both(source: &str, expected: &str) {
    let case = Case::new(source);
    for optimized in [false, true] {
        case.check(expected, optimized);
    }
}

#[test]
fn fused_string_operations_preserve_unicode_evaluation_and_fallback_slices() {
    both(
        r#"
events: list[str] = []
def source() -> str:
    events.append("source")
    return "\u001c  ΑBÇ한🙂  \u001f"
value: str = source().strip().lower()
print(value, value.startswith("αb"), value.endswith("🙂"), value.startswith(""))
print(len(source().strip().lower()[1:4]), events)
print(len(value[0:0]), len(value[1:9223372036854775807]), len(value[9223372036854775807:9223372036854775807]))
start: int = -2
print(len(value[start:]), len(value[1:4:2]), len(value[::-1]), len(value[1:4:1]))
try:
    print(len(value[::0]))
except ValueError:
    print("zero-step")
"#,
        "αbç한🙂 True True True\n3 ['source', 'source']\n0 4 0\n2 2 5 3\nzero-step\n",
    );
}

#[test]
fn string_length_specialization_respects_user_named_len() {
    both(
        r#"
def len(value: str) -> int:
    return 77
value: str = "αb한🙂"
print(len(value[1:3]))
"#,
        "77\n",
    );
}

#[test]
fn string_length_specialization_respects_regular_and_exception_classes_named_len() {
    both(
        r#"
class len:
    value: str
    def __init__(self, value: str) -> None:
        self.value = value
text: str = "αb한🙂"
item: len = len(text[1:3])
print(item.value)
"#,
        "b한\n",
    );
    both(
        r#"
class len(Exception):
    pass
text: str = "αb한🙂"
error: len = len(text[1:3])
print(str(error))
"#,
        "b한\n",
    );
}

#[test]
fn borrowed_container_receivers_allow_eager_argument_alias_mutation() {
    both(
        r#"
def mutate(values: list[int]) -> int:
    values.append(7)
    return 8
def mutate_mapping(values: dict[str, int]) -> int:
    values["a"] = 2
    return 9
def mutate_set(values: set[int]) -> int:
    values.add(2)
    return 3
def work() -> None:
    values: list[int] = [1, 2]
    alias: list[int] = values
    values.append(mutate(values))
    values.append(values.pop(0))
    print(values, values is alias)
    mapping: dict[str, int] = {"a": 1}
    mapping_alias: dict[str, int] = mapping
    print(mapping.get("a", mutate_mapping(mapping)), mapping_alias["a"])
    unique: set[int] = {1}
    set_alias: set[int] = unique
    unique.add(mutate_set(unique))
    print(len(unique), 2 in unique, 3 in set_alias)
work()
"#,
        "[2, 7, 8, 1] True\n2 2\n3 True True\n",
    );
}

#[test]
fn captured_receiver_rebindings_keep_the_pre_argument_snapshot() {
    both(
        r#"
def work() -> None:
    values: list[int] = [1]
    old: list[int] = values
    def rebind() -> int:
        nonlocal values
        values = [9]
        return 2
    values.append(rebind())
    print(old, values)
    mapping: dict[str, int] = {"a": 1}
    previous: dict[str, int] = mapping
    def replace() -> str:
        nonlocal mapping
        mapping = {"a": 9}
        return "a"
    print(mapping.get(replace(), 5), previous["a"], mapping["a"])
work()
"#,
        "[1, 2] [9]\n1 1 9\n",
    );
}
