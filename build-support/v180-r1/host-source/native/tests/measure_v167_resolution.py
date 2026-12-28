"""Predefined A/A calibration and A/B of the seven pending V166 CPU gates."""

import argparse
from pathlib import Path
import os
from statistics import median

from benchmark import run, save, summarize
from measure_v166_relative import read, sha, workloads
from regress_v164 import retain_output_hash


NAMES = (
    "v165/scalar-record-update", "v165/string-borrowed-slice-length",
    "v165/dict-random-read", "v165/dict-alias", "v165/dict-function-return",
    "final-long/long-independent-invocations", "final-long/long-permuted",
)
PAIRS = 16
BATCH_TARGET_NS = 200_000_000
BATCH_FLOOR_NS = 150_000_000
ENVIRONMENT = {"LC_ALL": "C", "TZ": "UTC", "PATH": "/usr/bin:/bin"}


def condition():
    paths = ("/sys/fs/cgroup/cpu.max", "/sys/fs/cgroup/cpu.stat", "/proc/loadavg")
    return {name: Path(name).read_text() for name in paths if Path(name).is_file()}


def control(count, floor, prior):
    adjusted_count = prior.get("confirmation_count", count)
    original = prior["cpu_samples"] if adjusted_count == count else []
    trials = original + prior.get("confirmation_cpu_samples", [])
    minimum = min(items[1]["cpu_ns"] - items[0]["cpu_ns"]
                  for trial in trials for items in trial.values())
    assert minimum >= floor
    repeats = (BATCH_TARGET_NS + minimum - 1) // minimum
    return adjusted_count, max(2, repeats + repeats % 2)


def measure(before, after, input_count, repeats, floor, phase, *, pair_count=PAIRS):
    paths = {"a": before, "b": after}
    pairs = []
    expected = {}
    for pair in range(pair_count):
        sample = []
        totals = {side: 0 for side in paths}
        individual = []
        for group in range(repeats):
            order = ("a", "b") if (pair + group) % 2 == 0 else ("b", "a")
            for side in order:
                counts = (0, input_count) if (pair + group) % 2 == 0 else (input_count, 0)
                times = {}
                for count in counts:
                    trial = retain_output_hash(run([paths[side]], count, split_cpu=True))
                    assert trial["status"] == 0, trial
                    expected.setdefault(count, trial["output_sha256"])
                    assert expected[count] == trial["output_sha256"], trial
                    sample.append({"arm": side, "input": count, **trial})
                    times[count] = trial["cpu_ns"]
                net = times[input_count] - times[0]
                individual.append(net)
                totals[side] += net
        pairs.append({"runs": sample, "net_cpu_ns": totals, "minimum_invocation_ns": min(individual)})
    minimum_batch = min(min(r["net_cpu_ns"].values()) for r in pairs)
    if minimum_batch <= 0:
        return {"cpu": {"verdict": "MEASUREMENT_UNRESOLVED"}, "pairs": pairs}
    ratios = [r["net_cpu_ns"]["b"] / r["net_cpu_ns"]["a"] for r in pairs]
    metric = summarize(ratios, 1.05, False)
    if (minimum_batch < BATCH_FLOOR_NS
            or (floor is not None and min(r["minimum_invocation_ns"] for r in pairs) < floor)):
        metric["verdict"] = "MEASUREMENT_UNRESOLVED"
    if phase == "aa" and metric["ci95"][0] < 1 / 1.05:
        metric["verdict"] = "MEASUREMENT_UNRESOLVED"
    center = median(ratios)
    return {"cpu": metric, "pair_ratio_min": min(ratios), "pair_ratio_max": max(ratios),
            "pair_ratio_mad": median(abs(ratio - center) for ratio in ratios), "pairs": pairs}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("aa", "ab"))
    parser.add_argument("prior", type=Path)
    parser.add_argument("rebuilt", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--calibration", type=Path)
    args = parser.parse_args()
    assert os.sched_getaffinity(0) == {3}, "pin this protocol to CPU 3 before launching"
    args.output.mkdir(parents=True, exist_ok=True)
    prior = read(args.prior)
    calibration = read(args.calibration) if args.calibration else None
    assert (args.phase == "aa") == (calibration is None)
    root = Path("target").resolve()
    archive = root / "native-v166/final-stability"
    os.environ.clear()
    os.environ.update(ENVIRONMENT)
    result = {"phase": args.phase, "affinity": sorted(os.sched_getaffinity(0)), "pairs_per_case": PAIRS,
              "environment": ENVIRONMENT, "batch_floor_ns": BATCH_FLOOR_NS,
              "prior_sha256": sha(args.prior), "before": condition(), "cases": {}}
    for name, before, after, count, _, _, floor, _ in workloads(root, archive, args.rebuilt, args.output):
        if name not in NAMES:
            continue
        previous = prior["cases"][name]
        assert sha(before) == previous["v166_sha256"] and previous["cpu"]["verdict"] == "MEASUREMENT_UNRESOLVED"
        input_count, repeats = control(count, floor, previous)
        if calibration:
            gate = calibration["cases"][name]
            assert gate["input"] == input_count and gate["repeats"] == repeats and gate["a_sha256"] == sha(before)
            if gate["cpu"]["verdict"] != "PASS":
                result["cases"][name] = {"cpu": {"verdict": "MEASUREMENT_UNRESOLVED"},
                                         "reason": "A/A has not established 5% resolution"}
                continue
            assert sha(after) == previous["v167_sha256"]
        else:
            after = before
        row = measure(before, after, input_count, repeats, floor, args.phase)
        result["cases"][name] = {"input": input_count, "repeats": repeats, "invocation_floor_ns": floor,
                                 "a_sha256": sha(before), "b_sha256": sha(after), **row}
        save(args.output / "results.json", result)
        print(name, input_count, repeats, row["cpu"], flush=True)
    assert set(result["cases"]) == set(NAMES)
    result["after"] = condition()
    save(args.output / "results.json", result)


if __name__ == "__main__":
    main()
