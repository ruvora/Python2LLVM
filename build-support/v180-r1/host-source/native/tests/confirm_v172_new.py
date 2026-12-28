"""Freeze the V172 candidate and confirm the 13 new workloads once."""

import argparse
import itertools
import math
from pathlib import Path
from statistics import median

from benchmark import run
from confirm_v169_r12 import condition
from measure_v171_record_fields import (
    new_cpu, preamble, read, rss_pairs, save, sha, staged, summarize_new, verify,
)

CASES = {f"C{index:02d}" for index in range(1, 14)}
ROOT = Path(__file__).resolve().parents[2]


def bindings(build, case, spec):
    return {arm: (build / case / arm, digest) for arm, digest in spec["elfs"].items()}


def freeze(candidate, build, output, cpu, long_cases=()):
    preamble(cpu)
    manifest = read(build / "built.json")
    assert manifest["compiler_sha256"] == sha(candidate) and set(manifest["cases"]) == CASES
    output.mkdir(parents=True, exist_ok=False)
    probe = ROOT / "target/native-v160/stabilized-bench/peak-rss"
    protocol = {"classification": "V172-r1 confirmatory", "cpu": cpu, "pairs_per_phase": 30,
                "rss_pairs": 15, "floor_ns_per_arm": 100_000_000, "target_ns_per_arm": 150_000_000,
                "calibration_cycles": [3, 15], "short_arm_ns": 1_000_000,
                "runner_sha256": sha(Path(__file__)),
                "build_sha256": sha(build / "built.json"), "compiler_sha256": sha(candidate),
                "probe": str(probe), "probe_sha256": sha(probe), "cases": {}}
    for case, spec in manifest["cases"].items():
        size = spec["input"]
        with staged(bindings(build, case, spec)) as arms:
            orders = list(itertools.permutations(arms))
            calibration = []
            for cycle in range(protocol["calibration_cycles"][-1]):
                if cycle == protocol["calibration_cycles"][0] and min(
                    median(row[arm][size]["cpu_ns"] - row[arm][0]["cpu_ns"] for row in calibration)
                    for arm in arms
                ) >= protocol["short_arm_ns"]:
                    break
                counts = (0, size) if cycle % 2 == 0 else (size, 0)
                timings = {}
                for arm in orders[cycle % len(orders)]:
                    timings[arm] = {count: run([arms[arm]], count, split_cpu=True) for count in counts}
                    assert all(row["status"] == 0 for row in timings[arm].values())
                    assert all(row["output"] == spec["smoke"][str(count)]
                               for count, row in timings[arm].items())
                calibration.append(timings)
        fastest = min(median(row[arm][size]["cpu_ns"] - row[arm][0]["cpu_ns"] for row in calibration)
                      for arm in spec["elfs"])
        assert fastest > 0, case
        target = 1_400_000_000 if case in long_cases else protocol["target_ns_per_arm"]
        groups = max(1, math.ceil(target / fastest))
        record = {"input": size, "elfs": spec["elfs"], "groups": groups, "calibration": calibration}
        if case in long_cases:
            record.update(floor_ns_per_arm=1_000_000_000, target_ns_per_arm=target)
        protocol["cases"][case] = record
    save(output / "protocol.json", protocol)


def measure(candidate, build, output, selected):
    path = output / "protocol.json"
    plan = read(path)
    assert plan["compiler_sha256"] == sha(candidate) and plan["runner_sha256"] == sha(Path(__file__))
    assert plan["build_sha256"] == sha(build / "built.json")
    preamble(plan["cpu"])
    probe = Path(plan["probe"])
    assert sha(probe) == plan["probe_sha256"]
    destination = output / "results.json"
    report = read(destination) if destination.exists() else {"protocol_sha256": sha(path), "cases": {}}
    assert report["protocol_sha256"] == sha(path)
    for case in selected or plan["cases"]:
        if case in report["cases"]:
            continue
        spec = plan["cases"][case]
        folder = output / case
        folder.mkdir()
        cpu, rss = folder / "cpu.jsonl", folder / "rss.json"
        with staged(bindings(build, case, spec)) as arms:
            before = condition(plan["cpu"])
            times = new_cpu(arms, spec, plan, cpu)
            peaks = rss_pairs(arms, probe, spec["input"], plan["rss_pairs"])
            after = condition(plan["cpu"])
        save(rss, peaks)
        row = summarize_new(times, peaks, plan, spec, before, after)
        report["cases"][case] = {**row, "before": before, "after": after,
                                 "cpu_sha256": sha(cpu), "rss_sha256": sha(rss)}
        save(destination, report)
        print(case, row["cpu"], row["rss"], flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("freeze", "measure", "verify"))
    parser.add_argument("candidate", type=Path)
    parser.add_argument("build", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", type=int, default=4)
    parser.add_argument("--case", choices=sorted(CASES), action="append")
    parser.add_argument("--long-case", choices=sorted(CASES), action="append", default=[])
    args = parser.parse_args()
    if args.action == "freeze":
        freeze(args.candidate, args.build, args.output, args.cpu, args.long_case)
    elif args.action == "measure":
        measure(args.candidate, args.build, args.output, args.case)
    else:
        verify(args.output)
