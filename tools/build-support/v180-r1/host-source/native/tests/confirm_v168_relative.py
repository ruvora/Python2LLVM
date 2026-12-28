"""One confirmation set for each unresolved V167 CPU result."""

import argparse
import math
import os
from pathlib import Path

from benchmark import save, summarize
from measure_v166_relative import read, sha
from measure_v167_resolution import BATCH_FLOOR_NS, measure
from measure_v168_relative import cases


def duration_valid(trials, floor):
    return bool(trials) and all(
        min(item["net_cpu_ns"].values()) >= BATCH_FLOOR_NS
        and item["minimum_invocation_ns"] >= floor for item in trials
    )


def recalibrate(root, rebuilt, original):
    folder = root / "relative-calibration-confirmation"
    folder.mkdir(exist_ok=True)
    original_aa = root / "relative-aa/results.json"
    calibration = read(original_aa)["cases"]
    steps = {}
    for name, row in original["cases"].items():
        if row.get("cpu", {}).get("reason") != "A/A did not resolve the 5% threshold":
            continue
        earlier = calibration[name]
        assert earlier["baseline_sha256"] == row["baseline_sha256"]
        steps[name] = {"input": row["input"], "groups": row["repeats"] * 4,
                       "floor": row["invocation_floor_ns"], "elf_sha256": row["baseline_sha256"]}
    protocol = {"initial_calibration_sha256": sha(original_aa), "pairs_per_stage": 16, "steps": steps}
    save(folder / "protocol.json", protocol)
    results = {"protocol_sha256": sha(folder / "protocol.json"), "cases": {}}
    for name, old, new, _, _, _, _, _ in cases(rebuilt, folder):
        if name not in steps:
            continue
        step = steps[name]
        assert sha(old) == sha(new) == step["elf_sha256"], name
        aa = measure(old, old, step["input"], step["groups"], step["floor"], "aa")
        row = {"aa": aa, "cpu": {"verdict": "MEASUREMENT_UNRESOLVED"}}
        if aa["cpu"]["verdict"] == "PASS":
            row["ab"] = measure(old, new, step["input"], step["groups"], step["floor"], "ab")
            row["cpu"] = row["ab"]["cpu"]
        results["cases"][name] = row
        save(folder / "results.json", results)
        print(name, aa["cpu"], row["cpu"], flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stabilization", type=Path)
    parser.add_argument("--recalibrate", action="store_true")
    parser.add_argument("--rebuilt", type=Path)
    args = parser.parse_args()
    root = args.stabilization.resolve()
    baseline = root / "relative-ab/results.json"
    candidate_elfs = root / "release-review/elf-audit"
    rebuilt = args.rebuilt.resolve() if args.rebuilt else (
        candidate_elfs if (candidate_elfs / "results.json").exists() else root / "elf-audit"
    )
    original = read(baseline)
    assert len(original["cases"]) == 90
    assert os.sched_getaffinity(0) == {3}
    if args.recalibrate:
        recalibrate(root, rebuilt, original)
        return
    folder = root / "relative-confirmation"
    folder.mkdir(exist_ok=True)
    steps = {}
    for name, row in original["cases"].items():
        if row.get("cpu", {}).get("verdict") != "MEASUREMENT_UNRESOLVED" or not row.get("pairs"):
            continue
        floor = row["invocation_floor_ns"]
        old_pairs = row["pairs"]
        minimum = min(item["minimum_invocation_ns"] for item in old_pairs)
        factor = max(1, math.ceil(floor / minimum) + 1) if 0 < minimum < floor else 1
        steps[name] = {"input": row["input"] * factor, "groups": 2 * row["repeats"],
                       "floor": floor, "pool": factor == 1 and duration_valid(old_pairs, floor),
                       "before": row["baseline_sha256"], "after": row["candidate_sha256"]}
    protocol = {"initial_sha256": sha(baseline), "pairs": 16, "steps": steps}
    protocol_file = folder / "protocol.json"
    if protocol_file.exists():
        assert read(protocol_file) == protocol, "the original confirmation protocol must agree"
    else:
        save(protocol_file, protocol)
    protocol_sha256 = sha(protocol_file)
    result_file = folder / "results.json"
    results = read(result_file) if result_file.exists() else {
        "protocol_sha256": protocol_sha256, "cases": {},
    }
    assert results["protocol_sha256"] == protocol_sha256
    for name, old, new, _, _, _, _, _ in cases(rebuilt, folder):
        if name not in steps or name in results["cases"]:
            continue
        step = steps[name]
        assert sha(old) == step["before"] and sha(new) == step["after"], name
        measured = measure(old, new, step["input"], step["groups"], step["floor"], "ab")
        trials = measured["pairs"]
        if step["pool"]:
            trials = original["cases"][name]["pairs"] + trials
        ratios = [pair["net_cpu_ns"]["b"] / pair["net_cpu_ns"]["a"] for pair in trials]
        cpu = summarize(ratios, 1.05, False)
        if not duration_valid(trials, step["floor"]):
            cpu["verdict"] = "MEASUREMENT_UNRESOLVED"
        results["cases"][name] = {"new": measured, "pooled_pairs": len(trials), "cpu": cpu}
        save(result_file, results)
        print(name, cpu, flush=True)


if __name__ == "__main__":
    main()
