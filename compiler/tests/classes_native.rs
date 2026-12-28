#![feature(rustc_private)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_CASE: AtomicUsize = AtomicUsize::new(0);

#[test]
fn automatic_attribute_and_name_errors_keep_real_receivers_and_preserve_explicit_context() {
    let case = ClassCase::new(
        r#"
explicit: AttributeError = AttributeError("manual", name=None)
class Box:
    @property
    def missing(self) -> int:
        raise AttributeError("property failed")
    @property
    def preserved(self) -> int:
        raise explicit

box: Box = Box()
try:
    print(box.missing)
except AttributeError as error:
    print(error.name, error.obj is box)
try:
    print(box.preserved)
except AttributeError as error:
    print(error is explicit, error.name is None, error.obj is None)
attribute: str = "unknown"
try:
    getattr(box, attribute)
except AttributeError as error:
    print(error.name, error.obj is box)
try:
    getattr(Box, "unknown")
except AttributeError as error:
    print(error.name, error.obj is Box)
if False:
    class Missing:
        pass
    def later() -> int:
        return 1
try:
    Missing()
except NameError as error:
    print(error.name)
try:
    later()
except NameError as error:
    print(error.name)
"#,
    );
    assert_eq!(
        case.stdout(false),
        "missing True\nTrue True True\nunknown True\nunknown True\nMissing\nlater\n"
    );
}

struct ClassCase {
    directory: PathBuf,
}

impl ClassCase {
    fn new(source: &str) -> Self {
        let index = NEXT_CASE.fetch_add(1, Ordering::Relaxed);
        let directory =
            std::env::temp_dir().join(format!("pyrustc classes {} {index}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("input.py"), source).unwrap();
        Self { directory }
    }

    fn stdout(&self, optimize: bool) -> String {
        let binary = self.directory.join(if optimize {
            "optimized.exe"
        } else {
            "program.exe"
        });
        let mut compiler = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        compiler
            .arg("build")
            .arg(self.directory.join("input.py"))
            .arg("-o")
            .arg(&binary);
        if optimize {
            compiler.arg("-O");
        }
        let result = compiler.output().unwrap();
        assert!(
            result.status.success(),
            "compiler failed:\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let result = Command::new(&binary).env("PATH", "").output().unwrap();
        assert!(
            result.status.success(),
            "program failed:\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            result.stderr.is_empty(),
            "unexpected stderr: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout)
            .unwrap()
            .replace("\r\n", "\n")
    }
}

impl Drop for ClassCase {
    fn drop(&mut self) {
        let temp = std::env::temp_dir();
        if !std::thread::panicking()
            && self.directory.starts_with(&temp)
            && self
                .directory
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("pyrustc classes "))
        {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

#[test]
fn constructors_callbacks_and_shared_fields_run_as_native_objects() {
    let case = ClassCase::new(
        r#"
class Counter:
    def __init__(self, value: int = 0) -> None:
        self.value: int = value
    def add(self, amount: int = 1) -> int:
        self.value = self.value + amount
        return self.value
    def __repr__(self) -> str:
        return "Counter(" + str(self.value) + ")"
    def __str__(self) -> str:
        return str(self.value)
    def __bool__(self) -> bool:
        return self.value > 0
    def __eq__(self, other: Counter) -> bool:
        return self.value == other.value
first: Counter = Counter(3)
alias: Counter = first
second: Counter = Counter(4)
print(alias.add(), first, first == second, first is alias, bool(first))
values: list[Counter] = [first, second]
print(values)
"#,
    );
    assert_eq!(
        case.stdout(false),
        "4 4 True True True\n[Counter(4), Counter(4)]\n"
    );
}

#[test]
fn polymorphism_super_and_class_default_shadowing_preserve_aliases() {
    let case = ClassCase::new(
        r#"
from collections.abc import Callable
class Base:
    value: int = 1
    def read(self) -> int:
        return self.value
class Derived(Base):
    def read(self) -> int:
        return super().read() + 10
def invoke(value: Base) -> int:
    return value.read()
child: Derived = Derived()
base: Base = child
print(invoke(base), base is child)
Derived.value = 5
print(Base.value, Derived.value, base.value)
base.value = 7
Derived.value = 9
print(base.value, Derived.value, Base.read(child))
method: Callable[[], int] = child.read
print(method())
"#,
    );
    assert_eq!(case.stdout(false), "11 True\n1 5 5\n7 9 7\n17\n");
    assert_eq!(case.stdout(true), "11 True\n1 5 5\n7 9 7\n17\n");
}

#[test]
fn cooperative_super_uses_the_concrete_c3_method_order() {
    let case = ClassCase::new(
        r#"
class Root:
    def label(self) -> str:
        return "R"
class Left(Root):
    def label(self) -> str:
        return "L" + super().label()
class Right(Root):
    def label(self) -> str:
        return "T" + super().label()
class Diamond(Left, Right):
    def label(self) -> str:
        return "D" + super().label()
value: Root = Diamond()
print(value.label())
"#,
    );
    assert_eq!(case.stdout(false), "DLTR\n");
}

#[test]
fn mutable_class_defaults_and_method_defaults_remain_shared() {
    let case = ClassCase::new(
        r#"
class Holder:
    items: list[int] = []
    def collect(self, values: list[int] = []) -> list[int]:
        values.append(1)
        return values
first: Holder = Holder()
second: Holder = Holder()
first.items.append(1)
print(second.items)
first.items = [2]
Holder.items = [3]
print(first.items, second.items)
print(first.collect())
print(second.collect())
"#,
    );
    assert_eq!(case.stdout(false), "[1]\n[2] [3]\n[1]\n[1, 1]\n");
}

#[test]
fn subtype_values_can_narrow_and_compare_across_native_variants() {
    let case = ClassCase::new(
        r#"
class Base:
    def __init__(self, value: int) -> None:
        self.value: int = value
    def __eq__(self, other: Base) -> bool:
        return self.value == other.value
class Child(Base):
    def extra(self) -> int:
        return self.value + 1
left: Base = Child(4)
right: Base = Base(4)
print(left == right, right == left, left is right)
print([left] == [right], left in [right])
print({"key": left} == {"key": right})
if isinstance(left, Child):
    print(left.extra())
"#,
    );
    assert_eq!(case.stdout(false), "True True False\nTrue True\nTrue\n5\n");
}

#[test]
fn container_equality_uses_subclass_priority_and_preserves_raised_error_identity() {
    let case = ClassCase::new(
        r#"
class Base:
    def __eq__(self, other: Base) -> bool:
        return True
class Child(Base):
    def __eq__(self, other: Base) -> bool:
        return False
left: Base = Base()
right: Base = Child()
print(left == right, right == left, [left] == [right], [right] == [left])
failure: BaseException = ValueError("callback")
class Probe:
    def __eq__(self, other: Probe) -> bool:
        raise failure
try:
    print([Probe()] == [Probe()])
except ValueError as error:
    print(error is failure)
"#,
    );
    assert_eq!(case.stdout(false), "False False False False\nTrue\n");
}

#[test]
fn augmented_class_attributes_evaluate_receivers_once_and_preserve_list_aliases() {
    let case = ClassCase::new(
        r#"
events: list[str] = []
class Base:
    value: int = 1
    values: list[int] = [3]
class Child(Base):
    pass
instance: Child = Child()
def receiver() -> Child:
    events.append("receiver")
    return instance
def amount() -> int:
    events.append("amount")
    return 2
receiver().value += amount()
print(events, instance.value, Child.value, Base.value)
Child.value += 4
alias: list[int] = instance.values
receiver().values *= 2
print(alias, instance.values, Base.values, instance.value, Child.value)
"#,
    );
    assert_eq!(
        case.stdout(false),
        "['receiver', 'amount'] 3 1 1\n[3, 3] [3, 3] [3, 3] 3 5\n"
    );
}

#[test]
fn class_length_protocol_and_type_names_preserve_python_behavior() {
    let case = ClassCase::new(
        r#"
class Sized:
    count: int = 2
    def __len__(self) -> int:
        return self.count
class Child(Sized):
    def __len__(self) -> int:
        return 4
class Truth(Sized):
    def __bool__(self) -> bool:
        return False
value: Sized = Child()
truth: Truth = Truth()
print(len(value), bool(value), len(truth), bool(truth))
print(Sized.__name__, Child.__name__, ValueError.__name__)
invalid: Sized = Sized()
invalid.count = -1
try:
    print(len(invalid))
except ValueError:
    print("negative length")
try:
    print(bool(invalid))
except ValueError:
    print("negative truth")
"#,
    );
    assert_eq!(
        case.stdout(false),
        "4 True 2 False\nSized Child ValueError\nnegative length\nnegative truth\n"
    );
}

#[test]
fn class_object_values_dispatch_constructors_fields_and_unbound_methods() {
    let case = ClassCase::new(
        r#"
from collections.abc import Callable
class Base:
    value: int = 1
    def __init__(self, value: int = 1) -> None:
        self.value = value
    def read(self) -> int:
        return self.value
class Child(Base):
    value: int = 2
    def read(self) -> int:
        return self.value + 10
kind: type[Base] = Child
instance: Base = kind(4)
print(kind.__name__, instance.read(), kind.value, Base.value)
kind.value = 8
print(Child.value, Base.value, instance.value)
method: Callable[[Base], int] = kind.read
print(kind.read(instance), method(instance))
kind = Base
print(kind().read(), method(instance))
"#,
    );
    assert_eq!(case.stdout(false), "Child 14 2 1\n8 1 4\n14 14\n1 14\n");
}

#[test]
fn reflection_uses_declared_descendant_schemas_and_preserves_argument_order() {
    let case = ClassCase::new(
        r#"
from collections.abc import Callable
events: list[str] = []
class Base:
    value: int = 1
    def read(self) -> int:
        return self.value
class Child(Base):
    label: str = "child"
    def read(self) -> int:
        return self.value + 10
value: Base = Child()
kind: type[Base] = type(value)
print(kind is Child, kind.__name__, type(ValueError("x")) is ValueError)
name: str = "label"
print(getattr(value, name), hasattr(value, name), hasattr(Base(), name))
setattr(value, name, "changed")
print(getattr(value, "label"), getattr(Base(), "label", "default"))
reader: Callable[[], int] = getattr(value, "read")
print(reader(), hasattr(value, "read"), hasattr(kind, "read"))
def fallback() -> str:
    events.append("fallback")
    return "unused"
print(getattr(value, "value", fallback()), events)
name = "value"
try:
    setattr(value, name, "wrong type")
except TypeError:
    print("type checked")
setattr(kind, "value", 5)
print(getattr(kind, "value"), getattr(value, "value"), Base.value)
print(getattr(value, "absent", None), hasattr(value, "absent"))
try:
    print(getattr(value, "absent"))
except AttributeError:
    print("missing")
"#,
    );
    assert_eq!(
        case.stdout(false),
        "True Child True\nchild True False\nchanged default\n11 True True\n1 ['fallback']\ntype checked\n5 5 1\nNone False\nmissing\n"
    );
}

#[test]
fn properties_static_methods_and_class_methods_preserve_binding() {
    let case = ClassCase::new(
        r#"
from collections.abc import Callable
class Counter:
    stored: int = 1
    @property
    def value(self) -> int:
        print("get")
        return self.stored
    @value.setter
    def value(self, value: int) -> None:
        print("set", value)
        self.stored = value
    @staticmethod
    def add(left: int, *, right: int = 2) -> int:
        return left + right
    @classmethod
    def make(cls, value: int = 3) -> Counter:
        instance: Counter = cls()
        instance.value = value
        return instance
class Child(Counter):
    pass
value: Counter = Child.make(4)
print(type(value) is Child, value.value, Counter.add(2), value.add(3, right=4))
value.value += 2
print(getattr(value, "value"), hasattr(value, "value"))
setattr(value, "value", 9)
builder: Callable[[int], Counter] = Child.make
second: Counter = builder(6)
print(type(second) is Child, second.value, value.value)
"#,
    );
    assert_eq!(
        case.stdout(false),
        "set 4\nget\nTrue 4 4 7\nget\nset 6\nget\nget\n6 True\nset 9\nset 6\nget\nget\nTrue 6 9\n"
    );
}

#[test]
fn method_variadic_keyword_only_and_keyword_dictionary_arguments_use_shared_binder() {
    let case = ClassCase::new(
        r#"
class Counter:
    def total(self, *values: int, scale: int = 1, **extras: int) -> int:
        result: int = 0
        item: int = 0
        key: str = ""
        for item in values:
            result += item
        for key in extras:
            print(key)
            result += extras[key]
        return result * scale
value: Counter = Counter()
pair: tuple[int, int] = (1, 2)
print(value.total(2, 3, scale=2, extra=4))
print(value.total(*pair, scale=3, first=4, second=5))
"#,
    );
    assert_eq!(case.stdout(false), "extra\n18\nfirst\nsecond\n36\n");
}

#[test]
fn property_and_class_method_super_dispatch_work_in_bound_thread_workers() {
    let case = ClassCase::new(
        r#"
from collections.abc import Callable
from pyrustc.concurrent import spawn, Thread
class Base:
    value: int = 2
    @property
    def doubled(self) -> int:
        return self.value * 2
    @classmethod
    def label(cls) -> str:
        return cls.__name__
    def add(self, amount: int) -> int:
        self.value += amount
        return self.doubled
class Child(Base):
    @property
    def doubled(self) -> int:
        return super().doubled + 1
    @classmethod
    def label(cls) -> str:
        return super().label() + ":child"
value: Base = Child()
operation: Callable[[int], int] = value.add
worker: Thread[int] = spawn(operation, 3)
print(worker.join(), value.value, Child.label(), value.doubled)
"#,
    );
    assert_eq!(case.stdout(false), "11 5 Child:child 11\n");
}

#[test]
fn native_strong_cycles_are_rejected_before_mutating_the_graph() {
    let case = ClassCase::new(
        r#"
from collections.abc import Callable
class Node:
    def __init__(self) -> None:
        self.next: Node | None = None
        self.operation: Callable[[], int] | None = None
    def read(self) -> int:
        return 7
first: Node = Node()
second: Node = Node()
try:
    first.next = first
except ValueError:
    print("self cycle")
first.next = second
try:
    second.next = first
except ValueError:
    print("indirect cycle")
try:
    first.operation = first.read
except ValueError:
    print("method cycle")
values: list[BaseException] = []
error: BaseException = StopIteration(values)
try:
    values.append(error)
except ValueError:
    print("list cycle")
dictionary: dict[str, BaseException] = {}
error = StopIteration(dictionary)
try:
    dictionary["cycle"] = error
except ValueError:
    print("dictionary cycle")
print(first.next is None, second.next is None, first.operation is None, len(values), len(dictionary))
first.next = None
second.next = first
print(second.read())
"#,
    );
    assert_eq!(
        case.stdout(false),
        "self cycle\nindirect cycle\nmethod cycle\nlist cycle\ndictionary cycle\nFalse True True 0 0\n7\n"
    );
}

#[test]
fn function_members_and_bound_methods_follow_python_identity_and_equality() {
    let case = ClassCase::new(
        r#"
from collections.abc import Callable
class Base:
    def read(self) -> int:
        return 7
    @staticmethod
    def twice(value: int) -> int:
        return value * 2
    @classmethod
    def label(cls) -> str:
        return cls.__name__
class Child(Base):
    pass
first: Child = Child()
second: Child = Child()
alias: Base = first
print(Base.twice is Child.twice, first.twice is Base.twice, Base.read is Child.read)
print(first.read is first.read, first.read == first.read, first.read == alias.read, first.read == second.read)
print(Child.label is Child.label, Child.label == Child.label, Child.label == Base.label, first.label == Child.label)
static: Callable[[int], int] = first.twice
unbound: Callable[[Base], int] = Child.read
print(static(4), unbound(first))
"#,
    );
    assert_eq!(
        case.stdout(false),
        "True True True\nFalse True True False\nFalse True False True\n8 7\n"
    );
}

#[test]
fn context_managers_exit_for_success_errors_returns_and_nested_scopes() {
    let case = ClassCase::new(
        r#"
from types import TracebackType
class Manager:
    def __init__(self, label: str, suppress: bool = False) -> None:
        self.label: str = label
        self.suppress: bool = suppress
    def __enter__(self) -> int:
        print("enter", self.label)
        return 7
    def __exit__(self, error_type: type[BaseException] | None, error: BaseException | None, traceback: TracebackType | None) -> bool:
        print("exit", self.label, error_type is None, error is None, traceback is None)
        return self.suppress
selected: int = 0
with Manager("normal") as selected:
    print(selected)
with Manager("suppressed", True):
    raise ValueError("body")
print("continued")
def early() -> int:
    with Manager("return"):
        return 9
print(early())
with Manager("outer"), Manager("inner"):
    print("nested")
"#,
    );
    assert_eq!(
        case.stdout(false),
        "enter normal\n7\nexit normal True True True\nenter suppressed\nexit suppressed False False False\ncontinued\nenter return\nexit return True True True\n9\nenter outer\nenter inner\nnested\nexit inner True True True\nexit outer True True True\n"
    );
}

#[test]
fn context_manager_exit_can_raise_and_failed_as_assignment_still_exits() {
    let case = ClassCase::new(
        r#"
from types import TracebackType
class Manager:
    def __enter__(self) -> int:
        return 1
    def __exit__(self, error_type: type[BaseException] | None, error: BaseException | None, traceback: TracebackType | None) -> bool:
        print("exit", error_type is IndexError)
        return True
values: list[int] = []
with Manager() as values[0]:
    print("unreachable")
print("after assignment failure")
class Failing:
    def __enter__(self) -> None:
        pass
    def __exit__(self, error_type: type[BaseException] | None, error: BaseException | None, traceback: TracebackType | None) -> None:
        raise TypeError("exit failed")
try:
    with Failing():
        raise ValueError("body failed")
except TypeError as error:
    print(error)
"#,
    );
    assert_eq!(
        case.stdout(false),
        "exit True\nafter assignment failure\nexit failed\n"
    );
}

#[test]
fn asynchronous_context_managers_await_cleanup_after_task_cancellation() {
    let case = ClassCase::new(
        r#"
import asyncio
from types import TracebackType
class Manager:
    async def __aenter__(self) -> int:
        await asyncio.sleep(0)
        print("async enter")
        return 3
    async def __aexit__(self, error_type: type[BaseException] | None, error: BaseException | None, traceback: TracebackType | None) -> bool:
        await asyncio.sleep(0)
        print("async exit", error_type is None)
        return False
async def worker() -> None:
    value: int
    async with Manager() as value:
        print(value)
        await asyncio.sleep(60)
async def main() -> None:
    task: asyncio.Task[None] = asyncio.create_task(worker())
    await asyncio.sleep(0)
    await asyncio.sleep(0)
    task.cancel()
    try:
        await task
    except asyncio.CancelledError:
        print("cancelled")
asyncio.run(main())
"#,
    );
    assert_eq!(
        case.stdout(false),
        "async enter\n3\nasync exit False\ncancelled\n"
    );
}
