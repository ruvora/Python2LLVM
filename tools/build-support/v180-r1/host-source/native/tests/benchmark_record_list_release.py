"""Freeze and run the expanded V169 paired CPU/RSS benchmark suite."""
import argparse
import math
import os
from pathlib import Path
import subprocess

from benchmark import rss_probe, run, save, summarize
from benchmark_record_list_pilot import sha
from measure_v166_relative import read
from record_list_contracts import RECORD


SHARED_APPEND = """\
def add(xs: list[Record], item: Record) -> None:
    xs.append(item)
"""

CASES = {
    "fixed": (9_000_000, """
state = 7
for i in range(n):
    a = Record(i % 17)
    b = Record(state % 31)
    slots: list[Record] = [a, b]
    slots[0].value = slots[1].value + 1
    state = (state * 17 + slots[0].value + i % 13) % 251
print(state)
"""),
    "sequential": (6_000_000, """
roots: list[Record] = [Record(13), Record(19)]
items: list[Record] = []
for i in range(n):
    items.append(roots[i % 2])
total = 0
for i in range(n):
    total += items[i].value
print(total)
"""),
    "random_read": (4_000_000, """
roots: list[Record] = [Record(13), Record(19)]
items: list[Record] = []
for i in range(n):
    items.append(roots[i % 2])
total = 0
state = 17
for i in range(n):
    state = (state * 48271) % 2147483647
    total += items[state % n].value
print(total)
"""),
    "alias": (12_000_000, """
def bump(xs: list[Record], alias: Record, i: int) -> int:
    item = xs[i % 2]
    item.value = item.value + 1
    return alias.value
a = Record(13)
b = Record(19)
xs: list[Record] = [a, b]
total = 0
for i in range(n):
    total += bump(xs, a, i)
print(total)
"""),
    "replacement": (8_000_000, """
def replace(xs: list[Record], index: int, value: Record) -> None:
    xs[index] = value
a = Record(13)
b = Record(19)
xs: list[Record] = [a, b]
total = 0
for i in range(n):
    xs[1] = xs[1]
    if i % 2 == 0:
        replace(xs, 0, a)
    else:
        replace(xs, 0, b)
    total += xs[0].value
print(total)
"""),
    "pop_last": (8_000_000, """
def pop_value(xs: list[Record]) -> Record:
    return xs.pop()
""" + SHARED_APPEND + """
a = Record(13)
b = Record(19)
xs: list[Record] = []
for i in range(16):
    if i % 2 == 0:
        add(xs, a)
    else:
        add(xs, b)
total = 0
for i in range(n):
    saved = pop_value(xs)
    if i % 2 == 0:
        add(xs, a)
    else:
        add(xs, b)
    total += saved.value
print(total)
"""),
    "slice": (1_200_000, """
def copy_span(xs: list[Record], start: int) -> list[Record]:
    return xs[start:start + 8]
""" + SHARED_APPEND + """
a = Record(13)
b = Record(19)
xs: list[Record] = []
for i in range(64):
    if i % 2 == 0:
        add(xs, a)
    else:
        add(xs, b)
total = 0
for i in range(n):
    start = i % 32
    copied = copy_span(xs, start)
    copied[0] = b
    total += copied[0].value + xs[start].value
print(total)
"""),
    "iteration": (1_500_000, """
a = Record(13)
b = Record(19)
c = Record(23)
d = Record(29)
total = 0
for j in range(n):
    xs: list[Record] = [a, b, c]
    for item in xs:
        if item is a:
            xs.pop(0)
            xs.append(d)
        total += item.value
print(total)
"""),
    "retained": (1_400_000, """
def preserve(i: int) -> Record:
    xs: list[Record] = [Record(i % 31), Record(23)]
    return xs[i % 2]
total = 0
for i in range(n):
    saved = preserve(i)
    total += saved.value
print(total)
"""),
    "calls": (16_000_000, """
def forward(xs: list[Record]) -> list[Record]:
    return xs
def selected(xs: list[Record], i: int) -> Record:
    return xs[i]
xs: list[Record] = [Record(13), Record(19)]
total = 0
for i in range(n):
    item = selected(forward(xs), i % 2)
    total += item.value
print(total)
"""),
    "distinct": (1_250_000, SHARED_APPEND + """
a: list[Record] = []
b: list[Record] = []
for i in range(n):
    item = Record(i % 31)
    add(a, item)
    add(b, item)
total = 0
for i in range(n):
    total += a[i].value + b[n - i - 1].value
print(total)
"""),
    "many": (1_000_000, SHARED_APPEND + """
a: list[Record] = []
b: list[Record] = []
c: list[Record] = []
d: list[Record] = []
for i in range(n):
    item = Record(i % 31)
    add(a, item)
    add(b, item)
    add(c, item)
    add(d, Record(i % 17))
total = 0
for i in range(n):
    total += a[i].value + b[n - i - 1].value + c[i].value + d[i].value
print(total)
"""),
}
CASES["pop_middle"] = (CASES["pop_last"][0], CASES["pop_last"][1].replace("xs.pop()", "xs.pop(5)"))


def native_source(body):
    # Helpers must be declared before they are used. The subset requires input
    # to be read in the module, so put it immediately after the helper definitions.
    setup = next(i for i, line in enumerate(body.splitlines(keepends=True))
                 if line.strip() and not line[0].isspace() and not line.startswith("def "))
    lines = body.splitlines(keepends=True)
    return RECORD + "".join(lines[:setup]) + "n = int(input())\n" + "".join(lines[setup:])


def build(args):
    args.output.mkdir(parents=True, exist_ok=False)
    support = Path(__file__).resolve().parents[1] / "src/backend"
    control = Path(__file__).with_name("record_list_release_control.rs")
    objects = []
    for kind in ("list", "record_list"):
        obj = args.output / f"{kind}.o"
        subprocess.run(["cc", "-O2", "-c", support / f"{kind}_support.c", "-o", obj], check=True)
        objects.extend(["-C", f"link-arg={obj}"])
    plan = {"cpu": args.cpu, "samples": 15, "floor_ns": 20_000_000, "compiler_sha256": sha(args.compiler),
            "control_sha256": sha(control), "script_sha256": sha(Path(__file__)),
            "rss_probe_sha256": sha(args.probe), "cases": {},
            "arms": ["native", "practical", "same_c_storage"],
            "input_order": "alternate [0,n] and [n,0] with arm order reversed on odd pairs"}
    calibration = read(args.calibrate) if args.calibrate else None
    reused = read(args.reuse / "protocol.json") if args.reuse else None
    if calibration:
        plan["calibration_results_sha256"] = sha(args.calibrate)
    for name, (count, body) in CASES.items():
        if args.case and name not in args.case:
            continue
        directory = args.output / name
        directory.mkdir()
        source = directory / "source.py"
        source.write_text(native_source(body))
        build_source = source
        if reused:
            build_source = args.reuse / name / "source.py"
            assert sha(source) == sha(build_source)
        subprocess.run([args.compiler, "build", build_source, "-O2", "-o", directory / "native"], check=True)
        for arm in plan["arms"][1:]:
            flags = ["--cfg", "matched", *objects] if arm == "same_c_storage" else []
            subprocess.run(["rustc", "-Awarnings", "-Copt-level=2", "-Coverflow-checks=yes",
                            "--cfg", name, *flags, control, "-o", directory / arm], check=True)
        minimum = calibration["cases"][name]["minimum_ns"] if calibration else 0
        groups = max(1, math.ceil(30_000_000 / minimum)) if 0 < minimum < plan["floor_ns"] else 1
        if reused:
            groups = reused["cases"][name]["groups"]
        plan["cases"][name] = {"input": count, "groups": groups, "source_sha256": sha(source),
                               "elfs": {arm: sha(directory / arm) for arm in plan["arms"]}}
    save(args.output / "protocol.json", plan)


def measure(args):
    plan = read(args.output / "protocol.json")
    assert sha(args.compiler) == plan["compiler_sha256"] and sha(args.probe) == plan["rss_probe_sha256"]
    assert not (args.output / "results.json").exists()
    os.sched_setaffinity(0, {plan["cpu"]})
    results = {"protocol_sha256": sha(args.output / "protocol.json"), "compiler_sha256": sha(args.compiler), "cases": {}}
    previous_plan = read(args.reuse / "protocol.json") if args.reuse else None
    previous = read(args.reuse / "results.json") if args.reuse else None
    if previous:
        assert previous["protocol_sha256"] == sha(args.reuse / "protocol.json")
        results["prior_results_sha256"] = sha(args.reuse / "results.json")
    for name, spec in plan["cases"].items():
        directory = args.output / name
        arms = plan["arms"]
        for arm, digest in spec["elfs"].items():
            assert sha(directory / arm) == digest
        if previous and previous_plan["cases"][name] == spec:
            earlier = previous["cases"][name]
            raw = args.reuse / name / "samples.json"
            assert sha(raw) == earlier["samples_sha256"]
            (directory / "samples.json").write_bytes(raw.read_bytes())
            results["cases"][name] = {**earlier, "prior_candidate_elf_identical": True}
            save(args.output / "results.json", results)
            print(name, "unchanged native and control ELFs", flush=True)
            continue
        samples, peaks = [], []
        for sample in range(plan["samples"]):
            pair = []
            for group in range(spec.get("groups", 1)):
                order = arms if (sample + group) % 2 == 0 else arms[::-1]
                inputs = (0, spec["input"]) if (sample + group) % 2 == 0 else (spec["input"], 0)
                pair.append({arm: {str(n): run([directory / arm], n) for n in inputs} for arm in order})
            peak = {arm: rss_probe(args.probe, [directory / arm], spec["input"]) for arm in order}
            samples.append(pair)
            peaks.append(peak)
            save(directory / "samples.json", {"cpu": samples, "rss": peaks})
            for group in pair:
                for n in map(str, inputs):
                    assert len({(row[n]["status"], row[n]["output"]) for row in group.values()}) == 1
                    assert group["native"][n]["status"] == 0
            assert len({r["output"] for r in peak.values()} | {row["native"][str(spec["input"])]["output"] for row in pair}) == 1
        count = str(spec["input"])
        net = [{arm: sum(row[arm][count]["cpu_ns"] - row[arm]["0"]["cpu_ns"] for row in pair)
                for arm in arms} for pair in samples]
        floor = min(min(row.values()) for row in net)
        cpu = {arm: (summarize([row[arm] / row["native"] for row in net], .90, True)
                     if floor >= plan["floor_ns"] else {"verdict": "MEASUREMENT_UNRESOLVED"}) for arm in arms[1:]}
        rss = {arm: summarize([row["native"]["peak_rss_kib"] / row[arm]["peak_rss_kib"] for row in peaks], 1.20, False)
               for arm in arms[1:]}
        results["cases"][name] = {"samples_sha256": sha(directory / "samples.json"),
                                  "minimum_ns": floor, "cpu": cpu, "rss": rss}
        save(args.output / "results.json", results)
        print(name, cpu, rss, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("build", "measure"))
    parser.add_argument("compiler", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("probe", type=Path)
    parser.add_argument("--cpu", type=int, default=0)
    parser.add_argument("--calibrate", type=Path)
    parser.add_argument("--reuse", type=Path)
    parser.add_argument("--case", choices=CASES, action="append", help="limit the build to named cases")
    args = parser.parse_args()
    (build if args.phase == "build" else measure)(args)
