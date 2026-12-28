#![feature(rustc_private)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pyrustc::modules::load_project;

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

struct ProjectFixture {
    root: PathBuf,
}

impl ProjectFixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "pyrustc-modules-{}-{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        Self { root }
    }

    fn write(&self, name: &str, source: &str) -> PathBuf {
        let path = self.root.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, source).unwrap();
        path
    }

    fn entry(&self, source: &str) -> PathBuf {
        self.write("main.py", source)
    }
}

impl Drop for ProjectFixture {
    fn drop(&mut self) {
        if self.root.parent() == Some(std::env::temp_dir().as_path())
            && self
                .root
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("pyrustc-modules-"))
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn imports_functions_and_preserves_local_shadowing() {
    let fixture = ProjectFixture::new();
    fixture.write(
        "maths.py",
        "value: int = 5\ndef calculate(value: int) -> int:\n    return value + 1\n",
    );
    let entry = fixture.entry(
        "import maths\nvalue: str = 'entry'\nprint(maths.calculate(4), maths.value, value)\n",
    );
    let project = load_project(&entry).unwrap();
    let program = project.analyze().unwrap();
    assert_eq!(program.functions.len(), 1);
    assert!(
        project
            .source
            .contains("def _pyrust_module_1_calculate(value: int)")
    );
    assert!(project.source.contains("return value + 1"));
    assert!(project.source.contains("_pyrust_module_0_value: str"));
    assert!(project.source.contains("_pyrust_module_1_value: int"));
}

#[test]
fn supports_from_import_aliases_and_reexports() {
    let fixture = ProjectFixture::new();
    fixture.write(
        "core.py",
        "def double(value: int) -> int:\n    return value * 2\n",
    );
    fixture.write("facade.py", "from core import double as run\n");
    let entry = fixture.entry("from facade import run as calculate\nprint(calculate(7))\n");
    let project = load_project(&entry).unwrap();
    project.analyze().unwrap();
    assert!(project.source.contains("print(_pyrust_module_2_double(7))"));
}

#[test]
fn initializes_imported_modules_once_at_the_first_import_position() {
    let fixture = ProjectFixture::new();
    fixture.write(
        "dependency.py",
        "print('dependency initialized')\nvalue: int = 3\n",
    );
    fixture.write(
        "consumer.py",
        "import dependency\nprint(dependency.value)\n",
    );
    let entry = fixture.entry("print('before')\nimport dependency\nprint('middle')\nimport consumer\nimport dependency\nprint('after')\n");
    let project = load_project(&entry).unwrap();
    project.analyze().unwrap();
    assert_eq!(project.source.matches("dependency initialized").count(), 1);
    assert!(
        project.source.find("'before'").unwrap()
            < project.source.find("dependency initialized").unwrap()
    );
    assert!(
        project.source.find("dependency initialized").unwrap()
            < project.source.find("'middle'").unwrap()
    );
    assert!(project.source.find("'middle'").unwrap() < project.source.rfind("'after'").unwrap());
}

#[test]
fn supports_packages_relative_imports_and_dotted_aliases() {
    let fixture = ProjectFixture::new();
    fixture.write("pkg/__init__.py", "print('package')\n");
    fixture.write("pkg/shared.py", "value: int = 8\n");
    fixture.write("pkg/calculations.py", "from .shared import value\ndef calculate(argument: int) -> int:\n    return argument + value\n");
    let entry = fixture.entry("import pkg.calculations as work\nprint(work.calculate(2))\n");
    let project = load_project(&entry).unwrap();
    project.analyze().unwrap();
    assert_eq!(project.modules.len(), 4);
    assert!(project.source.contains("_pyrust_import_value"));
}

#[test]
fn imports_submodules_from_package() {
    let fixture = ProjectFixture::new();
    fixture.write("pkg/__init__.py", "from . import helper\n");
    fixture.write("pkg/helper.py", "value: int = 9\n");
    let entry = fixture.entry("from pkg import helper as values\nprint(values.value)\n");
    let project = load_project(&entry).unwrap();
    project.analyze().unwrap();
    assert_eq!(project.modules.len(), 3);
}

#[test]
fn resolves_dotted_import_without_alias() {
    let fixture = ProjectFixture::new();
    fixture.write("pkg/__init__.py", "");
    fixture.write("pkg/data.py", "value: int = 2\n");
    let entry = fixture.entry("import pkg.data\nprint(pkg.data.value)\n");
    load_project(&entry).unwrap().analyze().unwrap();
}

#[test]
fn remaps_type_errors_to_the_original_file_and_unicode_column() {
    let fixture = ProjectFixture::new();
    let library = fixture.write("library.py", "값: int = 2\n오류: str = 값\n");
    let entry = fixture.entry("import library\n");
    let project = load_project(&entry).unwrap();
    let errors = project.analyze().unwrap_err();
    let error = errors
        .iter()
        .find(|error| error.message.contains("expected str"))
        .unwrap();
    assert_eq!(
        Path::new(&error.filename),
        fs::canonicalize(library).unwrap()
    );
    assert_eq!((error.line, error.column), (2, 11));
    assert!(!error.message.contains("_pyrust_module_"));
}

#[test]
fn preserves_source_mapping_after_names_change_length() {
    let fixture = ProjectFixture::new();
    fixture.write("values.py", "x: int = 2\n");
    let entry = fixture.entry("import values\nanswer: int = values.x + 1\n");
    let project = load_project(&entry).unwrap();
    let generated = project.source.rfind(" + 1").unwrap() as u32 + 3;
    let location = project.source_map.resolve(generated).unwrap();
    assert_eq!(
        Path::new(&location.filename),
        fs::canonicalize(entry).unwrap()
    );
    assert_eq!((location.line, location.column), (2, 26));
}

#[test]
fn static_module_cycles_preserve_initialization_once() {
    let fixture = ProjectFixture::new();
    fixture.write(
        "a.py",
        "print('a start')\nvalue: int = 1\nimport b\nprint('a end', b.value)\n",
    );
    fixture.write(
        "b.py",
        "print('b start')\nimport a\nvalue: int = a.value + 1\nprint('b end')\n",
    );
    let entry = fixture.entry("import a\nimport b\nprint('main', a.value, b.value)\n");
    let project = load_project(&entry).unwrap();
    project.analyze().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("cycle.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "a start\nb start\nb end\na end 2\nmain 1 2\n"
    );
}

#[test]
fn rejects_external_modules_and_stub_only_dependencies() {
    let fixture = ProjectFixture::new();
    let entry = fixture.entry("import os\n");
    let errors = load_project(&entry).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("was not found under"))
    );
    fixture.write("types_only.pyi", "value: int\n");
    let entry = fixture.entry("import types_only\n");
    let errors = load_project(&entry).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("no .py implementation"))
    );
}

#[test]
fn rejects_dynamic_uses_of_module_objects_and_missing_exports() {
    let fixture = ProjectFixture::new();
    fixture.write("data.py", "value: int = 1\n");
    let entry = fixture.entry("import data\nprint(data)\n");
    assert!(
        load_project(&entry)
            .unwrap_err()
            .iter()
            .any(|error| error.message.contains("statically known export"))
    );
    let entry = fixture.entry("from data import absent\n");
    assert!(
        load_project(&entry)
            .unwrap_err()
            .iter()
            .any(|error| error.message.contains("no export 'absent'"))
    );
}

#[test]
fn distinguishes_entry_and_imported_module_names() {
    let fixture = ProjectFixture::new();
    fixture.write("data.py", "print(__name__)\n");
    let entry = fixture.entry("import data\nprint(__name__)\n");
    let project = load_project(&entry).unwrap();
    assert!(project.source.contains("print(\"data\")"));
    assert!(project.source.contains("print(\"__main__\")"));
    project.analyze().unwrap();
}

#[test]
fn lambda_parameters_shadow_module_symbols() {
    let fixture = ProjectFixture::new();
    let entry = fixture.entry("from collections.abc import Callable\nvalue: str = 'global'\noperation: Callable[[int], int] = lambda value: value + 1\nprint(operation(2))\n");
    let project = load_project(&entry).unwrap();
    project.analyze().unwrap();
    assert!(project.source.contains("lambda value: value + 1"));
}

#[test]
fn inline_imports_preserve_valid_statement_boundaries() {
    let fixture = ProjectFixture::new();
    fixture.write("data.py", "def value() -> int:\n    return 1\n");
    let entry = fixture.entry("print('before'); import data; print(data.value())\n");
    load_project(&entry).unwrap().analyze().unwrap();
}

#[test]
fn fstring_global_references_are_renamed_without_changing_literal_text() {
    let fixture = ProjectFixture::new();
    let entry = fixture.entry("value: int = 2\nprint(f'value={value}')\n");
    let project = load_project(&entry).unwrap();
    project.analyze().unwrap();
    assert!(project.source.contains("f'value={_pyrust_module_0_value}'"));
}

#[test]
fn module_exception_aliases_use_the_same_binding_as_the_handler_body() {
    let fixture = ProjectFixture::new();
    let entry = fixture.entry(
        "try:\n    raise ValueError('value')\nexcept ValueError as error:\n    print(str(error))\n",
    );
    let project = load_project(&entry).unwrap();
    assert!(project.source.contains("as _pyrust_module_0_error:"));
    project.analyze().unwrap();
}

#[test]
fn native_project_preserves_import_initialization_and_global_shadowing() {
    let fixture = ProjectFixture::new();
    fixture.write("shared.py", "print('shared initialized')\nvalue: int = 5\ndef calculate(value: int) -> int:\n    return value + 1\ndef read_global() -> int:\n    return value\n");
    fixture.write(
        "consumer.py",
        "from shared import calculate as work\nprint(work(9))\n",
    );
    let entry = fixture.entry("print('before')\nimport shared\nvalue: str = 'entry'\nprint(shared.calculate(4), shared.read_global(), value)\nimport consumer\nimport shared\nprint('after')\n");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("project.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "before\nshared initialized\n5 5 entry\n10\nafter\n"
    );
}

#[test]
fn imported_class_forward_annotations_are_renamed_only_in_type_positions() {
    let fixture = ProjectFixture::new();
    fixture.write("models.py", "class Node:\n    def __init__(self) -> None:\n        self.next: 'Node | None' = None\n    def identity(self, value: 'Node') -> 'Node':\n        return value\n");
    let entry = fixture.entry("import models as model\nfrom models import Node as Alias\ndef identity(value: 'Alias') -> 'model.Node':\n    return value\nitem: model.Node = model.Node()\ntext: str = 'Alias model.Node Node'\nprint(text)\n");
    let project = load_project(&entry).unwrap();
    project.analyze().unwrap();
    assert!(project.source.contains("'Alias model.Node Node'"));
    assert!(project.source.contains("\"_pyrust_module_1_Node | None\""));
}

#[test]
fn native_async_imports_preserve_aliases_and_effective_return_types() {
    let fixture = ProjectFixture::new();
    let entry = fixture.entry("import asyncio as scheduling\nfrom asyncio import create_task as start, Task\nasync def work(value: int) -> int:\n    await scheduling.sleep(0)\n    return value + 1\nasync def main() -> int:\n    task: Task[int] = start(work(4))\n    result: int = await task\n    return result\nprint(scheduling.run(main()))\n");
    let project = load_project(&entry).unwrap();
    let program = project.analyze().unwrap();
    assert_eq!(program.async_functions.len(), 2);
    assert!(project.source.contains("_pyrust_asyncio_create_task"));
    assert!(project.source.contains("_pyrust_asyncio_run"));
}

#[test]
fn class_defaults_resolve_outer_names_until_the_class_binding_executes() {
    let fixture = ProjectFixture::new();
    let entry = fixture.entry("x: int = 5\nclass Example:\n    before: int = x\n    x: int = 1\n    after: int = x\nprint(Example.before, Example.after, x)\n");
    let project = load_project(&entry).unwrap();
    project.analyze().unwrap();
    assert!(project.source.contains("before: int = _pyrust_module_0_x"));
    assert!(project.source.contains("after: int = x"));
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("project.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "5 1 5\n"
    );
}

#[test]
fn from_global_imports_copy_bindings_and_preserve_shared_object_handles() {
    let fixture = ProjectFixture::new();
    fixture.write("a.py", "value: int = 1\nitems: list[int] = [2]\n");
    fixture.write("b.py", "from a import value, items\n");
    fixture.write("c.py", "from b import value\n");
    let entry=fixture.entry("import a\nimport b\nfrom a import value, items\na.value = 5\na.items.append(3)\nprint(value, b.value, items)\nvalue = 9\nprint(a.value, value, b.value)\nitems.append(4)\na.items = [99]\nprint(items, a.items, b.items)\nb.value = 7\nfrom b import value as imported_again\nimport c\nprint(imported_again, c.value, a.value, value)\n");
    let project = load_project(&entry).unwrap();
    project.analyze().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("snapshots.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "1 1 [2, 3]\n5 9 1\n[2, 3, 4] [99] [2, 3, 4]\n7 7 5 9\n"
    );
}

#[test]
fn partial_module_from_imports_fail_at_the_original_import_statement() {
    for source in [
        "from a import future\n",
        "from a import value\n",
        "from a import Future\n",
    ] {
        let fixture = ProjectFixture::new();
        fixture.write("a.py","import b\ndef future() -> int:\n    return 1\nvalue: int = 3\nclass Future:\n    pass\n");
        fixture.write("b.py", source);
        let entry = fixture.entry("import a\n");
        let project = load_project(&entry).unwrap();
        project.analyze().unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
            .arg("run")
            .arg(entry)
            .arg("-o")
            .arg(fixture.root.join("partial.exe"))
            .output()
            .unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("ImportError:") && error.contains("b.py") && error.contains("line 1"),
            "{error}"
        );
    }
}

#[test]
fn partial_module_attribute_reads_raise_attribute_error() {
    let fixture = ProjectFixture::new();
    fixture.write("a.py", "import b\nvalue: int = 3\n");
    fixture.write("b.py", "import a\nprint(a.value)\n");
    let entry = fixture.entry("import a\n");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("attribute.exe"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("AttributeError:") && error.contains("b.py") && error.contains("line 2"),
        "{error}"
    );
}

#[test]
fn module_global_access_effects_are_captured_by_named_lambda_and_class_workers() {
    let fixture = ProjectFixture::new();
    fixture.write("state.py", "value: int = 5\n");
    fixture.write("models.py","import state\nclass Item:\n    count: int = 1\n    def __str__(self) -> str:\n        return str(self.count + state.value)\n");
    let entry=fixture.entry("import state\nfrom models import Item\nfrom typing import Callable\nfrom pyrustc.concurrent import spawn, Thread\ndef read() -> int:\n    return state.value\noperation: Callable[[], int] = lambda: state.value + 1\ndef display(item: Item) -> int:\n    print(item)\n    return item.count\nstate.value = 8\nfirst: Thread[int] = spawn(read)\nsecond: Thread[int] = spawn(operation)\nprint(first.join(), second.join())\nitem: Item = Item()\nthird: Thread[int] = spawn(display, item)\nprint(third.join())\n");
    let executable = fixture.root.join("workers.exe");
    let compiled = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("build")
        .arg(entry)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let output = std::process::Command::new(executable)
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
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "8 9\n9\n1\n"
    );
}

#[test]
fn generic_function_and_class_imports_check_the_template_definition() {
    let fixture = ProjectFixture::new();
    fixture.write("models.py","def identity[T](value: T) -> T:\n    return value\nclass Box[T]:\n    def __init__(self, value: T) -> None:\n        self.value: T = value\n");
    let entry=fixture.entry("from models import identity, Box\nitem: Box[int] = Box[int](4)\nprint(identity[int](item.value))\n");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("generic.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "4\n"
    );
}
#[test]
fn failed_initializers_retry_at_control_flow_imports_and_clear_partial_state() {
    let fixture = ProjectFixture::new();
    fixture.write("state.py", "attempts: int = 0\n");
    fixture.write("unstable.py","import state\nstate.attempts += 1\nvalue: int = 10\ndef read(default: int = value) -> int:\n    return value + default\nif state.attempts == 1:\n    raise ValueError('first initialization')\nvalue = 20\nprint('initialized', state.attempts)\n");
    let entry=fixture.entry("try:\n    import unstable\nexcept ValueError as error:\n    print(str(error))\nimport unstable\nimport unstable\nimport state\nprint(unstable.value, unstable.read(), state.attempts)\n");
    let project = load_project(&entry).unwrap();
    assert!(project.runtime_modules);
    project.analyze().unwrap_or_else(|errors| {
        panic!(
            "{}\nSOURCE:\n{}",
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
            project.source
        )
    });
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("retry.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "first initialization\ninitialized 2\n20 30 2\n"
    );
}

#[test]
fn function_local_static_imports_execute_once_and_keep_value_snapshots_local() {
    let fixture = ProjectFixture::new();
    fixture.write("dependency.py","print('dependency initialized')\nvalue: int = 3\ndef add(value: int) -> int:\n    return value + 4\n");
    let entry=fixture.entry("def work(value: int) -> int:\n    import dependency as dep\n    from dependency import value as saved\n    from dependency import add as calculate\n    saved += value\n    return calculate(saved) + dep.value\nprint('before')\nprint(work(1), work(2))\n");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("local.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "before\ndependency initialized\n11 12\n"
    );
}
#[test]
fn retry_invalidates_escaped_functions_instances_and_static_import_aliases() {
    let fixture = ProjectFixture::new();
    fixture.write("state.py","from typing import Callable\nattempts: int = 0\nfunctions: list[Callable[[], int]] = []\nclass Base:\n    def read(self) -> int:\n        return 0\nobjects: list[Base] = []\n");
    fixture.write("observer.py","from unstable import read as original, Child as OriginalChild\nclass Derived(OriginalChild):\n    pass\ndef read_old() -> int:\n    return original()\n");
    fixture.write("unstable.py","import state\nstate.attempts += 1\nvalue: int = state.attempts\ndef read() -> int:\n    return value\nclass Child(state.Base):\n    def read(self) -> int:\n        return value\nstate.functions.append(read)\nstate.objects.append(Child())\nimport observer\nif state.attempts == 1:\n    raise ValueError('retry')\n");
    let entry=fixture.entry("try:\n    import unstable\nexcept ValueError:\n    print('failed')\nimport unstable\nimport state\nimport observer\ntry:\n    print(state.functions[0]())\nexcept ImportError:\n    print('old function')\ntry:\n    print(state.objects[0].read())\nexcept ImportError:\n    print('old object')\ntry:\n    print(observer.read_old())\nexcept ImportError:\n    print('old alias')\ntry:\n    print(observer.Derived().read())\nexcept ImportError:\n    print('old ancestor')\nprint(state.functions[1](), state.objects[1].read(), unstable.read())\n");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("stale.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "failed\nold function\nold object\nold alias\nold ancestor\n2 2 2\n"
    );
}

#[test]
fn failed_module_closes_its_generators_before_clearing_globals_and_keeps_successful_dependencies() {
    let fixture = ProjectFixture::new();
    fixture.write("state.py", "events: list[str] = []\nattempts: int = 0\n");
    fixture.write("successful.py","from typing import Generator\nimport state\ndef values() -> Generator[int, None, None]:\n    try:\n        yield 7\n    finally:\n        state.events.append('successful closed')\niterator: Generator[int, None, None] = values()\nprint(next(iterator))\n");
    fixture.write("unstable.py","from typing import Generator\nimport state\nimport successful\nstate.attempts += 1\nmessage: str = 'failed closed'\ndef values() -> Generator[int, None, None]:\n    try:\n        yield 1\n    finally:\n        state.events.append(message)\niterator: Generator[int, None, None] = values()\nprint(next(iterator))\nif state.attempts == 1:\n    raise ValueError('retry')\n");
    let entry=fixture.entry("try:\n    import unstable\nexcept ValueError:\n    print('caught')\nimport state\nprint(state.events)\nimport successful\nsuccessful.iterator.close()\nprint(state.events)\n");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("cleanup.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "7\n1\ncaught\n['failed closed']\n['failed closed', 'successful closed']\n"
    );
}
#[test]
fn thread_first_import_shares_initialization_effects_and_ready_thread_local_modules_remain_usable()
{
    let fixture = ProjectFixture::new();
    fixture.write("state.py", "count: int = 0\n");
    fixture.write(
        "safe.py",
        "import state\nstate.count += 1\nvalue: int = 7\ndef read() -> int:\n    return value\n",
    );
    fixture.write("affine.py","from typing import Coroutine\nasync def pending() -> int:\n    return 9\nlocal: Coroutine[int] = pending()\nvalue: int = 11\n");
    let entry=fixture.entry("from pyrustc.concurrent import spawn, Thread\ndef worker() -> int:\n    import safe\n    return safe.read()\ndef affine_worker() -> int:\n    import affine\n    return affine.value\nfirst: Thread[int] = spawn(worker)\nprint(first.join())\nimport safe\nimport state\nprint(safe.value, state.count)\nbefore: Thread[int] = spawn(affine_worker)\ntry:\n    print(before.join())\nexcept ImportError:\n    print('origin only')\nimport affine\nafter: Thread[int] = spawn(affine_worker)\nprint(after.join())\n");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("thread_import.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "7\n7 1\norigin only\n11\n"
    );
}
#[test]
fn import_alias_binding_errors_are_catchable_and_local_aliases_shadow_module_aliases() {
    let fixture = ProjectFixture::new();
    fixture.write(
        "dependency.py",
        "value: int = 4\ndef read() -> int:\n    return value\n",
    );
    fixture.write("broken.py", "raise ValueError('broken')\nvalue: int = 1\n");
    let entry=fixture.entry("try:\n    import broken\nexcept ValueError:\n    pass\ntry:\n    print(broken.value)\nexcept NameError:\n    print('unbound module')\ndef local() -> int:\n    try:\n        print(dependency.value)\n    except UnboundLocalError:\n        print('unbound local module')\n    try:\n        print(read())\n    except UnboundLocalError:\n        print('unbound local function')\n    import dependency\n    from dependency import read\n    return read() + dependency.value\nprint(local())\n");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("unbound.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "unbound module\nunbound local module\nunbound local function\n8\n"
    );
}
#[test]
fn comma_imports_bind_successful_names_before_a_later_import_failure() {
    let fixture = ProjectFixture::new();
    fixture.write("good.py", "value: int = 6\n");
    fixture.write("bad.py", "raise ValueError('bad')\nvalue: int = 0\n");
    let entry=fixture.entry("try:\n    import good as earlier, bad as later\nexcept ValueError:\n    print(earlier.value)\ntry:\n    print(later.value)\nexcept NameError:\n    print('later not bound')\n");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("comma.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "6\nlater not bound\n"
    );
}
#[test]
fn initializer_call_graph_keeps_foreign_thread_local_writes_on_the_origin_thread() {
    let fixture = ProjectFixture::new();
    fixture.write("foreign.py","from typing import Coroutine\nasync def pending() -> int:\n    return 1\ntoken: Coroutine[int] = pending()\ndef refresh() -> None:\n    global token\n    token = pending()\n");
    fixture.write(
        "target.py",
        "import foreign\nforeign.refresh()\nvalue: int = 13\n",
    );
    let entry=fixture.entry("from pyrustc.concurrent import spawn, Thread\nimport foreign\ndef work() -> int:\n    import target\n    return target.value\nfirst: Thread[int] = spawn(work)\ntry:\n    print(first.join())\nexcept ImportError:\n    print('origin write')\nimport target\nsecond: Thread[int] = spawn(work)\nprint(second.join())\n");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("effect.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "origin write\n13\n"
    );
}
#[test]
fn native_import_aliases_bind_at_the_import_statement_before_argument_evaluation() {
    let fixture = ProjectFixture::new();
    let entry=fixture.entry("from typing import Coroutine\ncount: int = 0\nasync def pending() -> int:\n    return 5\ndef make() -> Coroutine[int]:\n    global count\n    count += 1\n    return pending()\ndef work() -> int:\n    try:\n        print(run(make()))\n    except UnboundLocalError:\n        print('native alias unbound')\n    from asyncio import run\n    from pyrustc.concurrent import Queue\n    queue: Queue[int] = Queue()\n    queue.send(2)\n    return run(make()) + queue.recv()\nprint(work(), count)\n");
    let project = load_project(&entry).unwrap();
    project.analyze().unwrap_or_else(|errors| {
        panic!(
            "{}\n{}",
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
            project.source
        )
    });
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("run")
        .arg(entry)
        .arg("-o")
        .arg(fixture.root.join("native_alias.exe"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "native alias unbound\n7 1\n"
    );
}
