"""Build and explore the representative V172 workloads for one implementation stage."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess

from benchmark import run
from benchmark_record_field_release import checked, sha
from confirm_v169_r12 import condition
from measure_v171_record_fields import ARMS, new_cpu, preamble, rss_pairs, save, staged, summarize_new
from optional_contracts import ORDER
from trace_v171_record_fields import add_hooks


LIST = """\
class Box:
    values: list[int]
    def __init__(self, values: list[int]) -> None:
        self.values = values
"""
SOURCES = {
    "C01": (12_000_000, LIST + """
def work(n: int) -> int:
    parent = Box([3, 5, 7, 11])
    total = 0
    for i in range(n):
        index = i % 4
        total = total + parent.values[index]
    return total
"""),
    "C02": (3_000_000, """\
class Box:
    values: dict[int, int]
    def __init__(self, values: dict[int, int]) -> None:
        self.values = values

def work(n: int) -> int:
    parent = Box({0: 3, 1: 5, 2: 7, 3: 11})
    total = 0
    for i in range(n):
        key = i % 4
        total = total + parent.values[key]
    return total
"""),
    "C03": (250_000, LIST + """
def replace(value: int) -> list[int]:
    parent = Box([value])
    saved = parent.values
    parent.values = [31]
    return saved

def work(n: int) -> int:
    total = 0
    for i in range(n):
        saved = replace(i % 17)
        total = total + saved[0]
    return total
"""),
    "C04": (320_000, """\
class Item:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value

class Box:
    values: list[Item]
    def __init__(self, values: list[Item]) -> None:
        self.values = values

def shared(items: list[Item], value: int) -> int:
    left = Box(items)
    right = Box(items)
    item = left.values[0]
    item.value = value
    return right.values[0].value

def work(n: int) -> int:
    items = [Item(7)]
    total = 0
    for i in range(n):
        total = total + shared(items, i % 17)
    return total
"""),
}
A2_SOURCES = {
    "C05": (12_000_000, """\
class Mixed:
    label: str
    values: list[int]
    def __init__(self, label: str, values: list[int]) -> None:
        self.label = label
        self.values = values

def work(n: int) -> int:
    parent = Mixed("é🐍", [3, 5, 7, 11])
    total = 0
    for i in range(n):
        index = i % 4
        total = total + len(parent.label) + parent.values[index]
    return total
"""),
    "C06": (150_000, """\
class Text:
    label: str
    tag: int
    def __init__(self, label: str, tag: int) -> None:
        self.label = label
        self.tag = tag

def score(a: str, b: str) -> int:
    parent = Text(a + b, 4)
    saved = parent.label
    parent.label = b + a
    result = len(saved) + len(parent.label) + parent.tag
    if saved == "café🐍":
        result = result + 1
    return result

def work(n: int) -> int:
    total = 0
    for i in range(n):
        if i % 2 == 0:
            total = total + score("café", "🐍")
        else:
            total = total + score("한", "éé")
    return total
"""),
    "C07": (4_000, """\
class Text:
    label: str
    def __init__(self, label: str) -> None:
        self.label = label

def take(head: str, tail: str) -> str:
    root = head + tail
    parent = Text(root[2:5])
    return parent.label

def work(n: int) -> int:
    total = 0
    for i in range(n):
        if i % 2 == 0:
            saved = take(LARGE, "x")
        else:
            saved = take(LARGE, "yy")
        total = total + len(saved)
        if saved == "aaa":
            total = total + 1
    return total
""".replace("LARGE", '"' + "a" * 32768 + '"')),
}
NESTED_KEYS = [f"k{i:03d}" for i in range(100)]
A3_SOURCES = {
    "C08": (450_000, """\
def work(n: int) -> int:
    if n == 0:
        return 0
    inner = [7]
    outer: list[list[int]] = []
    for i in range(n):
        outer.append(inner)
    copy = outer[:]
    outer[0] = [11]
    inner[0] = 19
    saved = outer.pop()
    return len(copy) + len(outer) + copy[0][0] + saved[0]
"""),
    "C09": (220_000, """\
class Item:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value

def make(item: Item, n: int) -> dict[str, Item]:
    mapping: dict[str, Item] = {"value": item}
    outer: list[dict[str, Item]] = []
    for i in range(n):
        outer.append(mapping)
    for i in range(n):
        current = outer[i]["value"]
        current.value = current.value + 1
    return outer[0]

def work(n: int) -> int:
    if n == 0:
        return 0
    item = Item(3)
    saved = make(item, n)
    return saved["value"].value + item.value
"""),
    "C10": (1_800, """\
class Item:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value

def work(n: int) -> int:
    if n == 0:
        return 0
    keys: list[str] = KEYS
    shared = [Item(7)]
    alternate = [Item(11)]
    outer: dict[str, list[Item]] = {}
    for iteration in range(n):
        for i in range(100):
            outer[keys[i]] = shared
        for i in range(80):
            del outer[keys[i]]
        for i in range(70):
            outer[keys[i]] = alternate
    total = len(outer)
    for key in outer:
        total = (total * 3 + outer[key][0].value) % 97
    return total
""".replace("KEYS", json.dumps(NESTED_KEYS))),
}

A4_SOURCES = {
    "C11": (12_000_000, """\
def pick(i: int) -> int | None:
    if i % 2 == 0:
        return i
    return None

def score(value: int | None, enabled: bool | None) -> int:
    if value is None:
        return 3
    if enabled is not None:
        if enabled:
            return value % 503
    return 5

def work(n: int) -> int:
    total = 0
    for i in range(n):
        if i % 7 == 0:
            total = total + score(pick(i), None)
        else:
            total = total + score(pick(i), True)
    return total
"""),
    "C12": (300_000, """\
class Entry:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value

class Box:
    value: Entry | None
    def __init__(self, value: Entry | None) -> None:
        self.value = value

def protect(existing: Entry) -> Entry | None:
    parent = Box(existing)
    saved = parent.value
    parent.value = None
    parent.value = Entry(23)
    return saved

def work(n: int) -> int:
    source = Entry(5)
    total = 0
    for i in range(n):
        source.value = i % 17
        value = protect(source)
        if value is not None:
            total = total + value.value
    return total
"""),
    "C13": (1_500_000, ORDER + """
def order_items(order: Order) -> list[Item]:
    return order.items

def work(n: int) -> int:
    items = [Item("apple", 7), Item("bread", 11)]
    quantities: dict[str, int] = {"apple": 2, "bread": 3}
    order = Order(items, quantities, None)
    result = 0
    for i in range(n):
        if i % 2 == 0:
            order.discount = 3
        else:
            order.discount = None
        result = result + total(order)
    saved = order_items(order)
    return result + saved[0].price
"""),
}


def build(compiler, output, phase, selected=None):
    root = Path(__file__).resolve().parents[2]
    template = Path(__file__).with_name("container_field_control.rs")
    dependencies = root / "target/native-v171/stabilization/r8/bench/cargo"
    cargo = output / "cargo"
    (cargo / "src").mkdir(parents=True)
    for name in ("Cargo.toml", "Cargo.lock", "src/main.rs"):
        shutil.copyfile(dependencies / name, cargo / name)
    messages = checked(["cargo", "build", "--offline", "--locked", "--release", "--manifest-path",
                        cargo / "Cargo.toml", "--target-dir", cargo / "target", "--message-format=json"],
                       stdout=subprocess.PIPE).stdout
    libraries = {Path(path) for line in messages.splitlines() for path in json.loads(line).get("filenames", ())
                 if path.endswith(".rlib")}
    [indexmap] = [path for path in libraries if path.name.startswith("libindexmap-")]
    dependencies = [f"-Ldependency={path}" for path in sorted({path.parent for path in libraries})]
    objects = []
    units = {"list": [], "dict": [], "record_list": []}
    if phase != "a1":
        units.update(string=["-DPYR_REFERENCE_LIST_STRINGS"], ref_list=["-DPYR_REF_ELEMENT_EXPORTS"])
    if phase in {"a3", "a4", "r1"}:
        units["strrecord_dict"] = ["-DPYR_STRDICT_RECORD_VALUES"]
    if phase in {"a4", "r1"}:
        units["strdict"] = []
    for kind, flags in units.items():
        obj = output / f"{kind}.o"
        unit = "strdict" if kind == "strrecord_dict" else kind
        checked(["cc", "-O2", "-fPIC", "-ffunction-sections", *flags, "-c",
                 root / f"native/src/backend/{unit}_support.c", "-o", obj])
        objects.append(obj)
    manifest = {"compiler_sha256": sha(compiler), "control_source_sha256": sha(template), "cases": {}}
    if phase == "r1":
        sources = SOURCES | A2_SOURCES | A3_SOURCES | A4_SOURCES
    elif phase == "a4":
        sources = {case: A3_SOURCES[case] for case in ("C08", "C09")} | A4_SOURCES
    elif phase == "a3":
        sources = {"C06": A2_SOURCES["C06"], "C07": A2_SOURCES["C07"], **A3_SOURCES}
    elif phase == "a2":
        sources = {**SOURCES, **A2_SOURCES}
    else:
        sources = SOURCES
    manifest["phase"] = phase
    assert not selected or set(selected) <= set(sources)
    for case, (size, source) in sources.items():
        if selected and case not in selected:
            continue
        folder = output / case
        folder.mkdir()
        program = folder / "source.py"
        program.write_text(source + "\nprint(work(int(input())))\n", encoding="utf-8")
        checked([compiler, "build", program, "-O2", "-o", folder / "native"])
        for arm in ("practical", "same_c_storage"):
            storage = ["--cfg=matched", *(f"-Clink-arg={obj}" for obj in objects)] if arm == "same_c_storage" else [
                f"--extern=indexmap={indexmap}", *dependencies]
            checked(["rustc", "--edition=2024", "-Copt-level=2", "-Coverflow-checks=yes",
                     "-Ctarget-cpu=x86-64", "-Awarnings", f"--cfg={case.lower()}", *storage,
                     "--emit", f"link={folder / arm},llvm-ir={folder / arm}.ll", template], cwd=folder)
        inputs = (0, 137, size)
        smoke = {}
        for count in inputs:
            rows = [run([folder / arm], count) for arm in ARMS]
            assert all(row["status"] == 0 for row in rows), (case, rows)
            assert len({row["output"] for row in rows}) == 1, (case, count, rows)
            smoke[count] = rows[0]["output"]
        manifest["cases"][case] = {"source_sha256": sha(program), "input": size, "smoke": smoke,
                                  "elfs": {arm: sha(folder / arm) for arm in ARMS}}
    save(output / "built.json", manifest)


def measure(compiler, binaries, output, cpu, groups, previous, selected):
    manifest = json.loads((binaries / "built.json").read_bytes())
    assert sha(compiler) == manifest["compiler_sha256"]
    preamble(cpu)
    output.mkdir(parents=True, exist_ok=False)
    probe = Path(__file__).resolve().parents[2] / "target/native-v160/stabilized-bench/peak-rss"
    cases = {case: {"input": row["input"], "groups": groups, "elfs": row["elfs"]}
             for case, row in manifest["cases"].items() if not selected or case in selected}
    phase = "V172-r1" if manifest.get("phase") == "r1" else "V172-a4" if set(cases) & A4_SOURCES.keys() else "V172-a3" if set(cases) & A3_SOURCES.keys() else (
        "V172-a2" if set(cases) & A2_SOURCES.keys() else "V172-a1")
    protocol = {"classification": f"{phase} representative exploration", "cpu": cpu, "pairs_per_phase": 5,
                "rss_pairs": 5, "floor_ns_per_arm": 10_000_000, "probe_sha256": sha(probe),
                "runner_sha256": sha(Path(__file__)),
                "build_sha256": sha(binaries / "built.json"), "cases": cases}
    assert not selected or set(protocol["cases"]) == set(selected)
    if previous is not None:
        prior = json.loads((previous / "protocol.json").read_bytes())
        first = json.loads((previous / "results.json").read_bytes())
        assert prior["build_sha256"] == protocol["build_sha256"]
        assert set(protocol["cases"]) <= set(first["cases"])
        short_arms = {case for case, row in first["cases"].items()
                      if row["minimum_net_ns"] < prior["floor_ns_per_arm"]}
        if set(protocol["cases"]) == set(first["cases"]):
            assert short_arms
        else:
            assert set(protocol["cases"]) <= short_arms
        protocol["previous_results_sha256"] = sha(previous / "results.json")
        protocol["group_revision_reason"] = "Some first-run arms were below the minimum net CPU time."
    save(output / "protocol.json", protocol)
    report = {"protocol_sha256": sha(output / "protocol.json"), "cases": {}}
    for case, spec in protocol["cases"].items():
        folder = output / case
        folder.mkdir()
        with staged({arm: (binaries / case / arm, digest) for arm, digest in spec["elfs"].items()}) as arms:
            before = condition(cpu)
            cpu_times = new_cpu(arms, spec, protocol, folder / "cpu.jsonl")
            rss = rss_pairs(arms, probe, spec["input"], protocol["rss_pairs"])
            after = condition(cpu)
        save(folder / "rss.json", rss)
        result = summarize_new(cpu_times, rss, protocol, spec, before, after)
        report["cases"][case] = {**result, "before": before, "after": after,
                                 "cpu_sha256": sha(folder / "cpu.jsonl"), "rss_sha256": sha(folder / "rss.json")}
        save(output / "results.json", report)
        print(case, result["cpu"], result["rss"], flush=True)


def trace(build_dir, output, selected):
    output.mkdir(parents=True, exist_ok=False)
    tests = Path(__file__).resolve().parent
    backend = tests.parent / "src/backend"
    manifest = json.loads((build_dir / "built.json").read_bytes())
    objects = []
    cases = selected or manifest["cases"]
    assert set(cases) <= set(manifest["cases"])
    string_fields = bool(set(cases) & A2_SOURCES.keys())
    units = {"list": [], "dict": [], "record_list": []}
    if string_fields:
        units.update(string=["-DPYR_REFERENCE_LIST_STRINGS"], ref_list=["-DPYR_REF_ELEMENT_EXPORTS"])
    for kind, flags in units.items():
        obj = output / f"{kind}.o"
        checked(["cc", "-O2", "-fno-builtin-memcpy", "-DPYR_RECORD_DICT_MEASURE", *flags, "-c",
                 backend / f"{kind}_support.c", "-o", obj])
        objects.append(obj)
    wrappers = ("malloc", "calloc", "realloc", "free", "memcpy", "pyr_native_list_new",
                "pyr_native_list_retain", "pyr_native_list_release", "pyr_native_dict_new",
                "pyr_native_dict_retain", "pyr_native_dict_release")
    probes = ["record_container_field_probe.c", "record_field_release_probe.c", "container_field_descriptor_probe.c"]
    if string_fields:
        wrappers += ("pyr_native_ref_acquire", "pyr_native_ref_acquire_storage", "pyr_native_string_concat_shared")
        probes.append("string_field_probe.c")
    report = {"compiler_sha256": manifest["compiler_sha256"], "cases": {}}
    for case, info in manifest["cases"].items():
        if case not in cases:
            continue
        executable, ir, bc, obj = (output / f"{case}{suffix}" for suffix in ("", ".ll", ".bc", ".o"))
        native = build_dir / case / "native"
        assert sha(native) == info["elfs"]["native"]
        source = build_dir / case / "native.ll"
        ir.write_text(add_hooks(source.read_text()), encoding="utf-8")
        checked(["opt-19", "-passes=default<O2>", ir, "-o", bc])
        checked(["llc-19", "-filetype=obj", "-relocation-model=pic", bc, "-o", obj])
        checked(["cc", "-O2", "-Wl,--gc-sections", obj, *objects, "-I", backend,
                 *[tests / name for name in probes],
                 *[f"-Wl,--wrap={symbol}" for symbol in wrappers], "-o", executable])
        runs = {}
        for count in (0, 137):
            env = dict(os.environ)
            if case == "C04":
                env["PYR_TRACE_RECORD_LIST"] = "1"
            data = f"{count}\n".encode()
            result = checked([executable], input=data, capture_output=True, env=env)
            assert result.stdout == info["smoke"][str(count)].encode(), case
            counters = dict((kind, json.loads(value)) for kind, value in (
                line.split(" ", 1) for line in result.stderr.decode().splitlines()))
            runs[count] = counters
        if case in {"C01", "C02"}:
            assert runs[0] == runs[137], (case, runs)
        if case == "C04":
            descriptor = runs[137]["descriptor"]
            assert descriptor["element_count_unchanged"] > 0
            assert runs[137]["owners"]["c_releases"] == runs[0]["owners"]["c_releases"] == 1
        if case == "C05":
            assert runs[0] == runs[137] and runs[137]["string_fields"]["preparations"] == 0
        if case == "C07":
            observed = runs[137]["string_fields"]
            assert observed["detached_ranges"] == 137 and observed["detached_bytes"] == 411, observed
            assert observed["largest_root"] >= 32768 and observed["reads"] in {0, 137}, observed
        report["cases"][case] = {"native_sha256": sha(native), "trace_sha256": sha(executable), "runs": runs}
    save(output / "trace.json", report)
    print("Counters verified for", ", ".join(report["cases"]), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", type=Path)
    parser.add_argument("binaries", type=Path)
    parser.add_argument("--measure", type=Path)
    parser.add_argument("--trace", type=Path)
    parser.add_argument("--cpu", type=int, default=4)
    parser.add_argument("--groups", type=int, choices=(2, 12, 120), default=2)
    parser.add_argument("--previous-measurement", type=Path)
    parser.add_argument("--a2", action="store_true")
    parser.add_argument("--a3", action="store_true")
    parser.add_argument("--a4", action="store_true")
    parser.add_argument("--r1", action="store_true")
    parser.add_argument("--cases", nargs="+")
    args = parser.parse_args()
    if args.trace is not None:
        trace(args.binaries.resolve(), args.trace.resolve(), args.cases)
    elif args.measure is None:
        phase = "r1" if args.r1 else "a4" if args.a4 else "a3" if args.a3 else "a2" if args.a2 else "a1"
        build(args.compiler.resolve(), args.binaries.resolve(), phase, args.cases)
    else:
        measure(args.compiler.resolve(), args.binaries.resolve(), args.measure.resolve(), args.cpu,
                args.groups, args.previous_measurement, args.cases)
