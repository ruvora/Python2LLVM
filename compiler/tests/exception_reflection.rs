#![feature(rustc_private)]
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Case {
    root: PathBuf,
    path: PathBuf,
}
impl Case {
    fn new(source: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pyrustc-exception-reflection-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("main.py");
        fs::write(&path, source).unwrap();
        Self { root, path }
    }
    fn run(&self) -> String {
        let exe = self.root.join("program.exe");
        let built = Command::new(env!("CARGO_BIN_EXE_pyrustc"))
            .args([
                "build",
                self.path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let output = Command::new(exe)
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
        String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n")
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        if self.root.parent() == Some(std::env::temp_dir().as_path()) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn builtin_exception_reflection_preserves_arguments_metadata_defaults_and_context() {
    let case = Case::new(
        r#"
from typing import Callable
error: Exception = StopIteration(7)
replacement: tuple[int | str, ...] = (8, "changed")
setattr(error, "args", replacement)
print(getattr(error, "args") is replacement, getattr(error, "value"))
setattr(error, "value", 9)
print(getattr(error, "value"), getattr(error, "args"))
setattr(error, "args", [])
print(getattr(error, "args"))
setattr(error, "args", ())
print(getattr(error, "args"))
metadata: Exception = AttributeError("missing", name="original", obj=8)
print(getattr(metadata, "name"), getattr(metadata, "obj"))
setattr(metadata, "name", "renamed")
print(getattr(metadata, "name"), hasattr(metadata, "value"), hasattr(error, "value"))
events: list[str] = []
def fallback() -> str:
    events.append("default")
    return "fallback"
print(getattr(error, "absent", fallback()), events)
try:
    print(getattr(error, "absent"))
except AttributeError as missing:
    print(missing.name, missing.obj is error)
"#,
    );
    assert_eq!(
        case.run(),
        "True 7\n9 (8, 'changed')\n()\n()\noriginal 8\nrenamed False True\nfallback ['default']\nabsent True\n"
    );
}

#[test]
fn declared_exception_fields_properties_and_methods_support_dynamic_names() {
    let case = Case::new(
        r#"
from typing import Callable
class Detailed(ValueError):
    code: int
    def __init__(self, value: int) -> None:
        self.code = value
        super().__init__("payload")
    @property
    def doubled(self) -> int:
        return self.code * 2
    @doubled.setter
    def doubled(self, value: int) -> None:
        self.code = value // 2
    @property
    def readonly(self) -> int:
        return self.code
    @property
    def absent(self) -> int:
        raise AttributeError("getter is absent")
    def describe(self, prefix: str) -> str:
        return prefix + str(self.code)
error: Exception = Detailed(4)
print(getattr(error, "code"), getattr(error, "doubled"), hasattr(error, "describe"))
name: str = "code"
setattr(error, name, 7)
print(getattr(error, name))
name = "doubled"
setattr(error, name, 20)
method: Callable[[str], str] = getattr(error, "describe")
print(method("code:"), hasattr(error, "absent"), getattr(error, "absent", 99))
name = "code"
try:
    setattr(error, name, "bad")
except TypeError:
    print("type checked")
name = "readonly"
try:
    setattr(error, name, 1)
except AttributeError:
    print("read only")
print(getattr(error, "code"))
"#,
    );
    assert_eq!(
        case.run(),
        "4 8 True\n7\ncode:10 False 99\ntype checked\nread only\n10\n"
    );
}

#[test]
fn base_exception_reflection_uses_actual_descendant_schema() {
    let case = Case::new(
        r#"
class Base(Exception):
    pass
class Child(Base):
    extra: str = "child"
class Other(Base):
    pass
error: Base = Child()
other: Base = Other()
print(getattr(error, "extra"), hasattr(other, "extra"), getattr(other, "extra", "missing"))
name: str = "extra"
setattr(error, name, "updated")
print(getattr(error, name))
"#,
    );
    assert_eq!(case.run(), "child False missing\nupdated\n");
}
