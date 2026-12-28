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
fn exception_arguments_preserve_values_identity_and_lazy_display() {
    GeneratorCase::new(r#"
class Message:
    def __str__(self) -> str:
        print("display")
        return "message"
message: Message = Message()
error: Exception = ValueError(message)
print("constructed", len(error.args), error.args[0] is message)
print(error.args is error.args)
print(str(error))
print(repr(ValueError(1, "two", None)))
print(str(ValueError(1, "two")))
print(ValueError().args)
print(ValueError(None).args)
print(str(KeyError("missing")))
"#).assert_stdout("constructed 1 True\nTrue\ndisplay\nmessage\nValueError(1, 'two', None)\n(1, 'two')\n()\n(None,)\n'missing'\n");
}

#[test]
fn custom_stop_value_is_first_argument_and_other_args_do_not_widen_it() {
    GeneratorCase::new(
        r#"
class Finished(StopIteration):
    pass
other: Exception = ValueError("unrelated", False)
error: Exception = Finished(7, "detail")
value: int | None = error.value
print(value, error.args, isinstance(error, StopIteration))
empty: Exception = Finished()
print(empty.value, empty.args)
"#,
    )
    .assert_stdout("7 (7, 'detail') True\nNone ()\n");
}

#[test]
fn dynamic_exception_arguments_preserve_order_and_actual_union_values() {
    GeneratorCase::new(r#"
values: list[int | str] = [1, "two"]
error: Exception = ValueError(*values, None)
print(error.args, str(error), repr(error))
empty: dict[str, int] = {}
print(ValueError(**empty).args)
try:
    ValueError(1, reason=2)
except TypeError:
    print("keywords rejected")
try:
    ValueError(**{"reason": 1})
except TypeError:
    print("expanded keywords rejected")
"#).assert_stdout("(1, 'two', None) (1, 'two', None) ValueError(1, 'two', None)\n()\nkeywords rejected\nexpanded keywords rejected\n");
}

#[test]
fn generator_return_union_args_and_value_recover_actual_payload() {
    GeneratorCase::new(
        r#"
from typing import Generator

def stream() -> Generator[int, None, int | str]:
    yield 1
    return "done"

values: Generator[int, None, int | str] = stream()
print(next(values))
try:
    next(values)
except StopIteration as error:
    print(error.value, error.args, error.args is error.args)
try:
    print((1 // 0))
except ZeroDivisionError as error:
    print(len(error.args), isinstance(error.args[0], str))
"#,
    )
    .assert_stdout("1\ndone ('done',) True\n1 True\n");
}

#[test]
fn dynamic_union_arguments_validate_actual_values_at_thread_boundaries() {
    GeneratorCase::new(
        r#"
from typing import Callable
from pyrustc.concurrent import Thread, spawn

def worker(error: Exception) -> str:
    return str(error)

callback: Callable[[], int] = lambda: 9
values: list[int | Callable[[], int]] = [7]
safe: Exception = ValueError(*values)
thread: Thread[str] = spawn(worker, safe)
print(thread.join())
values = [callback]
local: Exception = ValueError(1, *values)
try:
    invalid: Thread[str] = spawn(worker, local)
except TypeError:
    print("later local argument rejected")
"#,
    )
    .assert_stdout("7\nlater local argument rejected\n");
}

#[test]
fn imported_module_initializers_contribute_argument_and_stop_value_types() {
    let case = GeneratorCase::new(
        r#"
from errors import general, finished
print(general.args, finished.value, finished.args)
"#,
    );
    fs::write(
        case.directory.join("errors.py"),
        r#"
class Finished(StopIteration):
    pass
general: Exception = ValueError(42, False)
finished: Exception = Finished(9, "detail")
"#,
    )
    .unwrap();
    case.assert_stdout("(42, False) 9 (9, 'detail')\n");
}

#[test]
fn exception_creation_defers_fallible_user_string_conversion() {
    GeneratorCase::new(
        r#"
class Broken:
    def __str__(self) -> str:
        print("display")
        raise LookupError("failed")

error: Exception = ValueError(Broken())
print("constructed")
try:
    print(str(error))
except LookupError as failure:
    print(str(failure))
"#,
    )
    .assert_stdout("constructed\ndisplay\nfailed\n");
}

#[test]
fn arguments_assignment_updates_aliases_and_keeps_stop_value_independent() {
    GeneratorCase::new(
        r#"
error: Exception = StopIteration(7)
alias: Exception = error
old: tuple[int | str, ...] = error.args
alias.args = [1, "changed"]
print(error.args, alias.args is error.args, error.value, old)
alias.args = ()
print(error.args, error.value)
"#,
    )
    .assert_stdout("(1, 'changed') True 7 (7,)\n() 7\n");
}

#[test]
fn custom_exception_typed_fields_share_updates_across_raise_and_aliases() {
    GeneratorCase::new(
        r#"
class Detailed(Exception):
    def __init__(self, code: int) -> None:
        self.code: int = code

error: Detailed = Detailed(7)
alias: Detailed = error
alias.code = 9
print(error.code, error.args)
try:
    raise error
except Detailed as caught:
    print(caught.code, caught is error)
"#,
    )
    .assert_stdout("9 (7,)\n9 True\n");
}

#[test]
fn custom_exception_methods_dispatch_overrides_and_preserve_definition_defaults() {
    GeneratorCase::new(
        r#"
class BaseError(Exception):
    code: int = 3
    def label(self, offset: int = 2) -> int:
        return self.code + offset

class ChildError(BaseError):
    def label(self, offset: int = 2) -> int:
        return self.code * offset

error: BaseError = ChildError()
print(error.label(4), error.label())
error.code = 5
arguments: list[int] = [3]
print(error.label(*arguments))
"#,
    )
    .assert_stdout("12 6\n15\n");
}

#[test]
fn custom_exception_super_initializers_and_display_protocols_use_shared_fields() {
    GeneratorCase::new(
        r#"
from pyrustc.concurrent import Thread, spawn

class Detailed(Exception):
    def __init__(self, code: int) -> None:
        self.code: int = code
        super().__init__("base", code)
    def __str__(self) -> str:
        return "code=" + str(self.code)
    def __repr__(self) -> str:
        return "Detailed(" + str(self.code) + ")"

def display(error: Detailed) -> str:
    return str(error)

error: Detailed = Detailed(7)
print(error.args, str(error), repr(error))
error.code = 9
thread: Thread[str] = spawn(display, error)
print(thread.join())
"#,
    )
    .assert_stdout("('base', 7) code=7 Detailed(7)\ncode=9\n");
}

#[test]
fn builtin_exception_keyword_metadata_keeps_actual_values_outside_args() {
    GeneratorCase::new(
        r#"
obj: list[int] = [1]
error: Exception = AttributeError("bad", name="field", obj=obj)
alias: Exception = error
print(error.args, error.name, error.obj is obj)
replacement: list[int] = [2]
alias.obj = replacement
print(error.obj is replacement)
missing: Exception = ImportError("bad", name="package", path="source", name_from="member")
print(missing.msg, missing.name, missing.path, missing.name_from)
options: dict[str, str] = {"name": "unknown"}
named: Exception = NameError(**options)
print(named.args, named.name)
try:
    ValueError(name="invalid")
except TypeError:
    print("keyword rejected")
"#,
    )
    .assert_stdout(
        "('bad',) field True\nTrue\nbad package source member\n() unknown\nkeyword rejected\n",
    );
}

#[test]
fn os_errors_preserve_specific_attributes_args_and_subclass_selection() {
    GeneratorCase::new(r#"
error: Exception = OSError(2, "missing", "first", None, "second")
print(type(error).__name__, isinstance(error, OSError), isinstance(error, IOError))
print(error.args, error.errno, error.strerror, error.filename, error.filename2)
empty_filename: Exception = OSError(2, "missing", None)
print(empty_filename.args, empty_filename.filename)
blocked: Exception = BlockingIOError(11, "busy", 3)
print(blocked.args, blocked.characters_written, blocked.filename)
class CustomOS(OSError):
    pass
custom: Exception = CustomOS(2, "missing", "file")
print(type(custom).__name__, isinstance(custom, FileNotFoundError), custom.args)
"#).assert_stdout("FileNotFoundError True True\n(2, 'missing') 2 missing first second\n(2, 'missing', None) None\n(11, 'busy', 3) 3 None\nCustomOS False (2, 'missing')\n");
}

#[test]
fn exception_value_cause_context_traceback_and_tuple_identity_are_shared() {
    GeneratorCase::new(
        r#"
error: Exception = StopIteration(7)
alias: Exception = error
arguments: tuple[int | str, ...] = (8, "next")
alias.args = arguments
alias.value = 11
print(error.args is arguments, error.args, error.value)
cause: Exception = ValueError("cause")
alias.__cause__ = cause
alias.__context__ = cause
alias.__suppress_context__ = False
print(error.__cause__ is cause, error.__context__ is cause, error.__suppress_context__)
try:
    raise error
except StopIteration as caught:
    alias.__traceback__ = caught.__traceback__
    print(error.__traceback__ is caught.__traceback__)
alias.__traceback__ = None
alias.__cause__ = None
print(error.__traceback__, error.__cause__)
try:
    cause.value = 1
except AttributeError:
    print("value rejected")
"#,
    )
    .assert_stdout("True (8, 'next') 11\nTrue True False\nTrue\nNone None\nvalue rejected\n");
}

#[test]
fn exception_properties_and_bound_methods_keep_aliases_identity_and_thread_effects() {
    GeneratorCase::new(
        r#"
from typing import Callable
from pyrustc.concurrent import Thread, spawn

class Detailed(Exception):
    code: int = 3
    @property
    def doubled(self) -> int:
        return self.code * 2
    @doubled.setter
    def doubled(self, value: int) -> None:
        self.code = value // 2
    def add(self, value: int) -> int:
        return self.code + value

error: Detailed = Detailed()
error.doubled = 10
operation: Callable[[int], int] = error.add
print(error.doubled, operation(2), error.add == error.add, error.add is error.add)
thread: Thread[int] = spawn(operation, 4)
print(thread.join())
"#,
    )
    .assert_stdout("10 7 True False\n9\n");
}

#[test]
fn erased_exception_payloads_keep_class_token_and_exception_subtype_variants() {
    GeneratorCase::new(
        r#"
class First:
    code: int = 1
class Second:
    code: int = 2
class Descendant(First):
    code: int = 5
class FirstError(Exception):
    code: int = 3
class SecondError(Exception):
    code: int = 4

def read_class(kind: type[Second]) -> int:
    return kind.code
def read_error(error: SecondError) -> int:
    return error.code
def read_union(error: FirstError | SecondError) -> int:
    if isinstance(error, SecondError):
        return error.code
    return 0
def read_descendant(kind: type[Descendant]) -> int:
    return kind.code

first: Exception = ValueError(First, FirstError())
second: Exception = ValueError(Second)
error: Exception = ValueError(SecondError())
print(read_class(*second.args), read_error(*error.args))
generic: Exception = SecondError()
arguments: list[Exception] = [generic]
kind: type[First] = Descendant
wrapped: Exception = ValueError(kind)
print(read_union(*arguments), read_descendant(*wrapped.args))
"#,
    )
    .assert_stdout("2 4\n4 5\n");
}

#[test]
fn automatic_name_and_attribute_errors_attach_source_names_and_receiver_identity() {
    GeneratorCase::new(
        r#"
try:
    later()
except NameError as error:
    print(error.name)

def later() -> int:
    return 1

class Item:
    pass

item: Item = Item()
try:
    getattr(item, "absent")
except AttributeError as error:
    print(error.name, error.obj is item)
"#,
    )
    .assert_stdout("later\nabsent True\n");
}

#[test]
fn custom_class_static_unbound_methods_and_explicit_builtin_initializers_work() {
    GeneratorCase::new(
        r#"
class Detailed(Exception):
    code: int = 3
    def add(self, value: int) -> int:
        return self.code + value
    @staticmethod
    def square(value: int) -> int:
        return value * value
    @classmethod
    def kind(cls) -> str:
        return cls.__name__

error: Detailed = Detailed()
print(Detailed.add(error, 2), Detailed.square(3), Detailed.kind(), error.kind(), error.square(4))
stop: Exception = StopIteration(1)
StopIteration.__init__(stop, 8)
print(stop.args, stop.value)
BaseException.__init__(stop, "changed")
print(stop.args, stop.value)
"#,
    )
    .assert_stdout("5 9 Detailed Detailed 16\n(8,) 8\n('changed',) 8\n");
}

#[test]
fn exception_super_uses_the_actual_descendant_c3_order_for_methods_and_initializers() {
    GeneratorCase::new(r#"
events: list[str] = []
class RootError(Exception):
    def __init__(self, value: int) -> None:
        events.append("root")
        self.value: int = value
    def chain(self) -> str:
        return "root"
    @classmethod
    def label(cls) -> str:
        return cls.__name__

class LeftError(RootError):
    def __init__(self, value: int) -> None:
        events.append("left")
        super().__init__(value + 1)
    def chain(self) -> str:
        return "left>" + super().chain()
    @classmethod
    def label(cls) -> str:
        return "left>" + super().label()

class RightError(RootError):
    def __init__(self, value: int) -> None:
        events.append("right")
        super().__init__(value + 2)
    def chain(self) -> str:
        return "right>" + super().chain()
    @classmethod
    def label(cls) -> str:
        return "right>" + super().label()

class DiamondError(LeftError, RightError):
    pass
class ReversedError(RightError, LeftError):
    pass

first: RootError = DiamondError(4)
print(first.value, first.chain(), events, DiamondError.label())
events.clear()
second: RootError = ReversedError(4)
print(second.value, second.chain(), events, ReversedError.label())
"#).assert_stdout("7 left>right>root ['left', 'right', 'root'] left>right>DiamondError\n7 right>left>root ['right', 'left', 'root'] right>left>ReversedError\n");
}

#[test]
fn erased_exception_class_object_limits_have_explicit_source_diagnostics() {
    for (source, message) in [
        (
            "kind: type[Exception] = ValueError\nerror: Exception = kind('message')\n",
            "dynamic construction through type[Exception]",
        ),
        (
            "class Detailed(Exception):\n    code: int = 1\nprint(Detailed.code)\n",
            "exception class field access is not implemented",
        ),
        (
            "from typing import Callable\nclass Detailed(Exception):\n    @staticmethod\n    def value() -> int:\n        return 1\noperation: Callable[[], int] = Detailed.value\n",
            "first-class unbound and static exception method values are not implemented",
        ),
    ] {
        let case = GeneratorCase::new(source);
        let output = Command::new(env!("CARGO_BIN_EXE_pyrustc"))
            .arg("check")
            .arg(&case.source)
            .output()
            .unwrap();
        assert!(
            !output.status.success(),
            "unsupported exception class operation was accepted"
        );
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains(message),
            "missing specific diagnostic: {error}"
        );
        assert!(
            error.contains("program.py:"),
            "missing original source location: {error}"
        );
    }
}

#[test]
fn exception_augmented_fields_properties_and_args_evaluate_each_location_once() {
    GeneratorCase::new(
        r#"
events: list[str] = []
class Detailed(Exception):
    code: int = 1
    @property
    def doubled(self) -> int:
        events.append("get")
        return self.code * 2
    @doubled.setter
    def doubled(self, value: int) -> None:
        events.append("set")
        self.code = value // 2

error: Detailed = Detailed()
def receiver() -> Detailed:
    events.append("receiver")
    return error
def rhs() -> int:
    events.append("rhs")
    return 3

receiver().code += rhs()
print(error.code, events)
events.clear()
receiver().doubled += rhs()
print(error.code, events)
stop: Exception = StopIteration(1)
old: tuple[int | str, ...] = stop.args
extra: tuple[int | str, ...] = (2,)
stop.args += extra
print(stop.args, old, stop.args is old)
"#,
    )
    .assert_stdout(
        "4 ['receiver', 'rhs']\n5 ['receiver', 'get', 'rhs', 'set']\n(1, 2) (1,) False\n",
    );
}

#[test]
fn tuple_arithmetic_preserves_finite_types_nested_aliases_and_operand_order() {
    GeneratorCase::new(
        r#"
shared: list[int] = [1]
fixed: tuple[list[int], int] = (shared, 2)
tail: tuple[str, ...] = ("x",)
joined: tuple[list[int] | int | str, ...] = fixed + tail
repeated: tuple[list[int] | int, ...] = 2 * fixed
shared.append(3)
print(joined, repeated, repeated[0] is shared, repeated[2] is shared)
print((1, "x") + (True,), fixed * -1, () + ())
events: list[int] = []
def values() -> tuple[int]:
    events.append(1)
    return (7,)
def count() -> int:
    events.append(2)
    return 2
print(values() * count(), events)
"#,
    )
    .assert_stdout(
        "([1, 3], 2, 'x') ([1, 3], 2, [1, 3], 2) True True\n(1, 'x', True) () ()\n(7, 7) [1, 2]\n",
    );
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
