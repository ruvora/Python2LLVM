"""Freeze D01-D12 source inputs and compare native output to a CPython oracle."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

from project_contracts import MODEL, SERVICE

INPUTS = (0, 1, 2, 17, 137)

CELL = """\
class Cell:
    value: int

    def __init__(self, value: int) -> None:
        self.value = value
"""

SOURCES = {
    "D01": {"main.py": CELL + """\
    def step(self, delta: int) -> int:
        self.value += delta
        return self.value

def increment(value: int) -> int:
    return value + 1

cell = Cell(0)
count = int(input())
for i in range(count):
    cell.step(increment(i % 7))
print(cell.value)
"""},
    "D02": {"main.py": """\
def fresh() -> list[int]:
    return [1]

def arg(trace: list[int], value: int) -> int:
    trace.append(value)
    return value

def route(left: int, /, right: int = 2, *, tail: int = 3,
          shared: list[int] = fresh()) -> int:
    shared.append(left)
    return 100 * left + 10 * right + tail + len(shared)

trace: list[int] = []
total = 0
count = int(input())
for i in range(count):
    total += route(arg(trace, i % 5), tail=arg(trace, 3), right=arg(trace, 2))
    total += route(0)
sequence = 0
for value in trace:
    sequence = (sequence * 7 + value) % 8191
print(total)
print(sequence)
"""},
    "D03": {"main.py": CELL + """\
class Box:
    item: Cell

    def __init__(self, item: Cell) -> None:
        self.item = item

def read_box(value: int) -> int:
    box = Box(Cell(value))
    return box.item.value

count = int(input())
total = 0
for i in range(count):
    total += read_box(i % 127)
print(total)
"""},
    "D04": {"main.py": CELL + """\
    def step(self, delta: int) -> int:
        self.value += delta
        return self.value

    def dispatch(self, delta: int) -> int:
        return self.step(delta)

class Derived(Cell):
    def step(self, delta: int) -> int:
        self.value += 2 * delta
        return self.value

base = Cell(1)
derived = Derived(2)
alias = derived
count = int(input())
for i in range(count):
    base.dispatch(i % 5)
    derived.dispatch(i % 5)
print(alias is derived)
print(base.value)
print(alias.value)
"""},
    "D05": {"main.py": """\
def lookup(entries: dict[int, int], key: int) -> int:
    return entries[key]

def propagate(entries: dict[int, int], key: int) -> int:
    try:
        return lookup(entries, key)
    except KeyError:
        raise

def consume(entries: dict[int, int], key: int) -> int:
    try:
        return propagate(entries, key)
    except KeyError:
        return -1

entries: dict[int, int] = {0: 6}
count = int(input())
total = 0
for i in range(count):
    total += consume(entries, i % 2)
print(total)
"""},
    "D06": {"main.py": CELL + """\
def evaluate(cell: Cell, value: int) -> int:
    try:
        if value % 3 == 2:
            raise ValueError()
        return value
    finally:
        cell.value += 1

def consume(cell: Cell, value: int) -> int:
    try:
        return evaluate(cell, value)
    except ValueError:
        return -2

cell = Cell(0)
count = int(input())
total = 0
for i in range(count):
    total += consume(cell, i % 97)
print(total)
print(cell.value)
"""},
    "D07": {"main.py": """\
def visit(values: list[int]) -> int:
    alias = values
    total = 0
    for value in values:
        total += value
        if value == 3:
            alias.append(5)
    return total

total = 0
count = int(input())
for i in range(count):
    total += visit([2, 3])
print(total)
"""},
    "D08": {"main.py": """\
def visit(entries: dict[int, int], value: int) -> int:
    result = 0
    for key in entries:
        result = 10 * result + key
        entries[key] = value + key
    return result + entries[1]

entries: dict[int, int] = {2: 0, 1: 0, 4: 0}
total = 0
count = int(input())
for i in range(count):
    total += visit(entries, i % 97)
print(total)
"""},
    "D09": {"main.py": """\
def visit(values: list[int]) -> int:
    cursor = iter(values)
    alias = cursor
    total = next(alias)
    for value in cursor:
        total += value
        break
    total += next(alias)
    for unused in cursor:
        total += unused
    else:
        total += 7
    try:
        return next(alias)
    except StopIteration:
        return total

values: list[int] = [1, 2, 3]
total = 0
count = int(input())
for i in range(count):
    total += visit(values)
print(total)
"""},
    "D10": {
        "init_model.py": "count = int(input())\ntotal = 0\nfor i in range(count):\n    total += i % 97\nprint(1)\n",
        "interface.py": "from init_model import total\n",
        "main.py": "import init_model\nfrom interface import total\nimport init_model\nprint(init_model.total)\nprint(total)\n",
    },
    "D11": {
        "reference_model.py": CELL,
        "reference_service.py": """\
from reference_model import Cell

def use(cell: Cell, delta: int) -> Cell:
    cell.value += delta
    return cell
""",
        "main.py": """\
from reference_model import Cell
from reference_service import use

cell = Cell(0)
alias = cell
count = int(input())
for i in range(count):
    alias = use(cell, 1)
print(alias is cell)
print(alias.value)
""",
    },
    "D12": {
        "model.py": MODEL,
        "service.py": SERVICE,
        "main.py": """\
from model import Item, Order
from service import quote

count = int(input())
total = 0
for i in range(count):
    item = Item("tea", price=10)
    order = Order([item], {"tea": 2})
    total += quote(order, surcharge=3)
    del order.quantities["tea"]
    total += quote(order)
print(total)
""",
    },
}


def sha(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def materialize(root):
    result = {}
    for case, sources in SOURCES.items():
        directory = root / case
        directory.mkdir(parents=True, exist_ok=True)
        for name, source in sources.items():
            (directory / name).write_bytes(source.encode("utf-8"))
        result[case] = {name: sha(directory / name) for name in sources}
    return result


def run(command, value):
    env = {**os.environ, "PYTHONIOENCODING": "utf-8"}
    finished = subprocess.run(command, input=f"{value}\n", env=env, capture_output=True, text=True,
                              encoding="utf-8", timeout=30, check=True)
    assert not finished.stderr, (command, value, finished.stderr)
    return finished.stdout


def check_allocation_failures(default_app, case, level, obj, objects, expected):
    app = default_app.with_suffix(".allocation-probe")
    probe = Path(__file__).with_name("record_container_field_probe.c")
    if not probe.exists():
        probe = Path("/baseline-src/native/tests/record_container_field_probe.c")
    subprocess.run(["cc", "-no-pie", "-fsanitize=address,undefined", obj, *objects, probe,
                    *[f"-Wl,--wrap={symbol}" for symbol in ("malloc", "calloc", "realloc", "free")],
                    "-o", app], timeout=60, check=True)

    def attempt(index):
        env = {**os.environ, "PYR_FAIL_AT": str(index)}
        process = subprocess.run([app], input="2\n", text=True, encoding="utf-8", env=env,
                                 capture_output=True, timeout=30)
        diagnostic, tag, counts = process.stderr.rpartition("probe ")
        assert tag, (case, level, index, process)
        stats = json.loads(counts)
        assert stats["allocations"] == stats["frees"], (case, level, index, stats)
        return {**stats, "stdout": process.stdout, "diagnostic": diagnostic, "exit": process.returncode}

    normal = attempt(0)
    assert normal["exit"] == 0 and normal["stdout"] == expected and not normal["diagnostic"], normal
    assert normal["failed"] == 0, normal
    failures = []
    for index in range(1, normal["attempts"] + 1):
        failure = attempt(index)
        assert failure["exit"] == failure["failed"] == 1 and "MemoryError" in failure["diagnostic"], (
            case, level, index, failure,
        )
        failures.append({"attempt": index, **failure})
    return {"elf_sha256": sha(app), "input": 2, "normal": normal, "failures": failures}


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("output", type=Path)
    group = cli.add_mutually_exclusive_group(required=True)
    group.add_argument("--python", type=Path)
    group.add_argument("--compiler", type=Path)
    group.add_argument("--rustc", type=Path)
    group.add_argument("--sanitized-support", type=Path)
    cli.add_argument("--matched", action="store_true", help="link the exact native C support objects")
    args = cli.parse_args()
    output = args.output.resolve()
    files = materialize(output)
    oracle = output / "oracle.json"
    if args.python:
        version = subprocess.check_output([args.python, "--version"], text=True).strip()
        assert version == "Python 3.14.8", version
        stdout = {case: {str(value): run([args.python, "-B", output / case / "main.py"], value)
                         for value in INPUTS} for case in files}
        oracle.write_text(json.dumps({"reference": version, "sources": files, "stdout": stdout}, indent=2) + "\n",
                          encoding="utf-8")
    elif args.compiler:
        expected = json.loads(oracle.read_bytes())
        assert expected["sources"] == files
        results = {}
        for case in files:
            results[case] = {}
            for level in ("O0", "O2"):
                app = output / case / f"native-{level}"
                compile_ = subprocess.run([args.compiler.resolve(), "build", output / case / "main.py",
                                           f"-{level}", "-o", app], capture_output=True, text=True, timeout=90)
                assert compile_.returncode == 0, (case, level, compile_.stderr)
                for value in INPUTS:
                    assert run([app], value) == expected["stdout"][case][str(value)], (case, level, value)
                results[case][level] = {"elf_sha256": sha(app), "matched_inputs": INPUTS}
            print(f"{case} O0/O2 matched {len(INPUTS)} inputs each", flush=True)
        (output / "native-results.json").write_text(json.dumps({"compiler_sha256": sha(args.compiler),
            "oracle_sha256": sha(oracle), "cases": results}, indent=2) + "\n", encoding="utf-8")
    elif args.rustc:
        expected = json.loads(oracle.read_bytes())
        assert expected["sources"] == files
        source = Path(__file__).with_name("execution_workloads_practical.rs").resolve()
        rust_version = subprocess.check_output([args.rustc, "--version"], text=True).strip()
        results = {}
        flags = ["--edition=2024", "-C", "opt-level=2", "-C", "overflow-checks=yes",
                 "-C", "target-cpu=x86-64"]
        arm = "same-c-storage" if args.matched else "practical"
        storage_source = source.with_name("execution_workloads_storage.rs")
        native = json.loads((output / "native-results.json").read_bytes())
        assert native["oracle_sha256"] == sha(oracle)
        for case in files:
            directory = output / case
            app = directory / arm
            assert sha(directory / "native-O2") == native["cases"][case]["O2"]["elf_sha256"]
            objects = [obj for obj in sorted(directory.glob("native-O2.*.o"))
                       if not obj.name.endswith(".asan.o")] if args.matched else []
            storage_flags = ["--cfg", "matched", "-A", "dead_code", *(
                f"-Clink-arg={object_}" for object_ in objects)] if args.matched else []
            build = subprocess.run([args.rustc, *flags, *storage_flags, "--cfg", case.lower(),
                                    source, "-o", app], timeout=60, capture_output=True, text=True)
            assert build.returncode == 0, (case, arm, build.stderr)
            for value in INPUTS:
                assert run([app], value) == expected["stdout"][case][str(value)], (case, value)
            results[case] = {"elf_sha256": sha(app), "matched_inputs": INPUTS,
                             "support_objects": {object_.name: sha(object_) for object_ in objects}}
            print(f"{case} {arm} Rust matched {len(INPUTS)} inputs", flush=True)
        (output / f"{arm}-results.json").write_text(json.dumps({"rust_version": rust_version,
            "flags": flags, "source_sha256": sha(source), "storage_source_sha256": sha(storage_source) if args.matched else None,
            "native_results_sha256": sha(output / "native-results.json"),
            "oracle_sha256": sha(oracle), "cases": results},
            indent=2) + "\n", encoding="utf-8")
    else:
        import re
        import shutil

        expected = json.loads(oracle.read_bytes())
        native_path = output / "native-results.json"
        native = json.loads(native_path.read_bytes())
        assert native["oracle_sha256"] == sha(oracle) and expected["sources"] == files
        objects = sorted(args.sanitized_support.resolve().glob("sanitized-*.o"))
        assert objects
        os.environ.update(ASAN_OPTIONS="detect_leaks=1:halt_on_error=1",
                          UBSAN_OPTIONS="halt_on_error=1")
        results = {}
        fault_results = {}
        for case in files:
            results[case] = {}
            for level in ("O0", "O2"):
                directory = output / case
                binary = directory / f"native-{level}"
                ir = binary.with_suffix(".opt.ll")
                tagged = binary.with_suffix(".asan.ll")
                obj = binary.with_suffix(".asan.o")
                app = binary.with_suffix(".asan")
                assert sha(binary) == native["cases"][case][level]["elf_sha256"]
                tagged.write_text(re.sub(r"^(define .*) \{$", r"\1 sanitize_address {",
                                         ir.read_text(), flags=re.MULTILINE), encoding="utf-8")
                subprocess.run([shutil.which("opt-19") or "opt", "-passes=asan", "-S", tagged, "-o", tagged],
                               timeout=60, check=True)
                subprocess.run([shutil.which("llc-19") or "llc", "-relocation-model=pic", "-filetype=obj",
                                tagged, "-o", obj], timeout=60, check=True)
                subprocess.run(["cc", "-no-pie", "-fsanitize=address,undefined", obj, *objects, "-o", app],
                               timeout=60, check=True)
                for value in INPUTS:
                    assert run([app], value) == expected["stdout"][case][str(value)], (case, level, value)
                results[case][level] = {"sanitized_elf_sha256": sha(app), "input_ir_sha256": sha(ir),
                                        "matched_inputs": INPUTS}
                if case in {"D02", "D03", "D07", "D12"}:
                    fault_results[f"{case}-{level}"] = check_allocation_failures(
                        app, case, level, obj, objects, expected["stdout"][case]["2"])
            print(f"{case} O0/O2 sanitizer matched {len(INPUTS)} inputs each", flush=True)
        (output / "sanitizer-results.json").write_text(json.dumps({"native_results_sha256": sha(native_path),
            "oracle_sha256": sha(oracle), "support_objects": {obj.name: sha(obj) for obj in objects},
            "leak_detection": True, "cases": results}, indent=2) + "\n", encoding="utf-8")
        (output / "allocation-failure-results.json").write_text(json.dumps(fault_results, indent=2) + "\n",
                                                               encoding="utf-8")
        print(f"{sum(len(row['failures']) for row in fault_results.values())} injected failures; "
              f"{len(fault_results)} normal controls")
