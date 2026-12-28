"""Exploratory ownership comparisons. These samples are separate from release gates."""
import argparse
from hashlib import file_digest
import os
from pathlib import Path
from statistics import median
import subprocess

from benchmark import cpu_pin, rss_probe, run, save
from benchmark_strdict import PY_HELPER
from record_list_contracts import RECORD


def sha(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def cases():
    for key in ("int", "str"):
        a, b = ("0", "1") if key == "int" else ("'first'", "'second'")
        item = "i - 10" if key == "int" else "letters(i)"
        program = RECORD + "\nn = int(input())\n"
        if key == "str":
            program = PY_HELPER + "\n" + program
        yield key + "-fixed", 1_500_000, program + f"""
left = Record(13)
right = Record(19)
total = 0
for i in range(n):
    table: dict[{key}, Record] = {{{a}: left, {b}: right}}
    table[{a}].value = i % 31
    total += table[{a}].value + table[{b}].value
print(total)
"""
        yield key + "-external", 5_000_000, program + f"""
def read(left: Record, right: Record, count: int) -> int:
    table: dict[{key}, Record] = {{{a}: left, {b}: right}}
    total = 0
    for i in range(count):
        if i % 2 == 0:
            total += table[{a}].value
        else:
            total += table[{b}].value
    return total
print(read(Record(13), Record(19), n))
"""
        yield key + "-unique", 160_000, program + f"""
table: dict[{key}, Record] = {{}}
for i in range(n):
    table[{item}] = Record(i % 31)
total = 0
for k in table:
    total += table[k].value
print(total)
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("initial", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--candidate", type=Path)
    parser.add_argument("--rss-probe", type=Path, required=True)
    args = parser.parse_args()
    initial = args.initial.resolve()
    assert sha(initial) == "626a1ecc23e2fef7d495dd032fbf60617e6f1e64269e39b153abe443bd482970"
    compilers = {"initial_shared": initial}
    if args.candidate:
        compilers["candidate"] = args.candidate.resolve()
    args.output.mkdir(parents=True)
    cpu = cpu_pin()
    pairs = 7
    protocol = {"classification": "exploratory", "cpu": cpu, "pairs": pairs,
                "compiler_sha256": {name: sha(path) for name, path in compilers.items()},
                "rss_probe_sha256": sha(args.rss_probe), "cases": {}}
    results = {}
    for name, count, program in cases():
        case = args.output / name
        case.mkdir()
        source = case / "source.py"
        source.write_text(program)
        apps = {arm: case / arm for arm in compilers}
        for arm, compiler in compilers.items():
            subprocess.run([compiler, "build", source, "-O2", "-o", apps[arm]],
                           env={**os.environ, "PATH": "/usr/bin:/bin"}, check=True, stdout=subprocess.DEVNULL)
        protocol["cases"][name] = {"n": count, "source_sha256": sha(source),
                                   "elf_sha256": {arm: sha(app) for arm, app in apps.items()}}
        save(args.output / "protocol.json", protocol)
        measurements = []
        for pair in range(pairs):
            order = tuple(apps) if pair % 2 == 0 else tuple(reversed(apps))
            inputs = (0, count) if pair % 2 == 0 else (count, 0)
            rows = {arm: {n: run([apps[arm]], n) for n in inputs} for arm in order}
            for n in inputs:
                assert all(rows[arm][n]["status"] == 0 for arm in order)
                assert len({rows[arm][n]["output"] for arm in order}) == 1, name
            rss = {arm: rss_probe(args.rss_probe, [apps[arm]], count) for arm in order}
            measurements.append({"order": order, "inputs": inputs, "rows": rows, "rss": rss})
        save(case / "samples.json", measurements)
        results[name] = {
            arm: {
                "median_net_cpu_ns": median(row["rows"][arm][count]["cpu_ns"] - row["rows"][arm][0]["cpu_ns"]
                                           for row in measurements),
                "median_rss_kib": median(row["rss"][arm]["peak_rss_kib"] for row in measurements),
            } for arm in apps
        }
        save(args.output / "results.json", results)
        print(name, results[name], flush=True)


if __name__ == "__main__":
    main()
