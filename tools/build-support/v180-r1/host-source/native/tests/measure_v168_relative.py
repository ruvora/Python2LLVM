"""Measure the approved V167 workload on the V168 candidate."""

import argparse
import math
import os
from pathlib import Path

from benchmark import rss_probe, save
from measure_v166_relative import read, rebuild_independent, sha
from measure_v167_resolution import condition, measure
from regress_v164 import retain_output_hash


ROOT = Path("target").resolve()
BASE = ROOT / "native-v167/stabilization/final"
PILOT = ROOT / "native-v168"
UNRESOLVED = ("benchmark/owned", "final-long/long-random")


def cases(rebuilt, output):
    evidence = read(BASE / "release-evidence.json")
    previous = read(ROOT / "native-v167/product-layouts/candidate-final/v166-relative/relative.json")
    for name, record in evidence["v166"].items():
        baseline, candidate = BASE / "v166-elf" / name, rebuilt / name
        if name == "independent-final/long-lookups":
            baseline = BASE / "v166-ab/independent"
            archive = ROOT / "native-v166/final-stability/independent-final"
            candidate = rebuild_independent(archive, rebuilt / "independent-final/original", output)
        data = previous["cases"][name]
        n = data.get("confirmation_count", data["count"])
        floor = data["floor_ns"]
        prior_time = data.get("cpu", {}).get("minimum_ns", floor)
        yield name, baseline, candidate, record, n, data["rss_count"], floor, prior_time

    for name, record in evidence["product"].items():
        suite, label = name.split("/")
        baseline, candidate = BASE / name, rebuilt / name
        if suite == "independent":
            baseline = baseline.with_name(f"{label}-independent") / "native"
            candidate = candidate.with_name(f"{label}-independent") / "native"
        data = read(BASE / suite / "results.json")["cases"][label]
        n = data["n"]
        floor = 20_000_000
        prior_time = data.get("cpu_median_ns", {}).get("native", floor)
        if record["cpu"]["verdict"] != "PASS":
            record = {metric: value for metric, value in record.items() if metric != "cpu"}
        yield name, baseline, candidate, record, n, n, floor, prior_time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("aa", "ab", "rss"))
    parser.add_argument("candidate", type=Path)
    parser.add_argument("rebuilt", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--aa", type=Path)
    parser.add_argument("--cpu", type=int, default=3)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    assert os.sched_getaffinity(0) == {args.cpu}
    assert (args.phase == "ab") == bool(args.aa)
    calibration = read(args.aa) if args.aa else None
    probe = PILOT / "pilot-static-cache/peak-rss"
    os.environ.update(LC_ALL="C", TZ="UTC")
    result = {"phase": args.phase, "compiler_sha256": sha(args.candidate), "cpu": args.cpu,
              "before": condition(), "cases": {}}
    for name, old, new, expected, n, rss_n, floor, prior in cases(args.rebuilt, args.output):
        if args.phase == "rss" and "rss" not in expected:
            continue
        if args.phase == "aa" and name not in UNRESOLVED:
            continue
        assert sha(old) == expected["elf_sha256"], name
        batch = max(2, math.ceil(200_000_000 / max(floor, prior)))
        batch += batch % 2
        row = {"input": n, "rss_input": rss_n, "repeats": batch, "invocation_floor_ns": floor,
               "baseline_sha256": sha(old), "candidate_sha256": sha(old if args.phase == "aa" else new)}
        if args.phase != "rss" and "cpu" in expected:
            if calibration and name in UNRESOLVED:
                gate = calibration["cases"][name]
                assert all(gate[key] == row[key] for key in ("baseline_sha256", "input", "repeats"))
                if gate["cpu"]["verdict"] != "PASS":
                    row["cpu"] = {"verdict": "MEASUREMENT_UNRESOLVED",
                                  "reason": "A/A did not resolve the 5% threshold"}
            if "cpu" not in row:
                row.update(measure(old, new if args.aa else old, n, batch, floor, args.phase))
        if args.phase in ("ab", "rss") and "rss" in expected:
            samples = []
            for i in range(15):
                arms = [("v167", old), ("v168", new)]
                if i % 2:
                    arms.reverse()
                sample = {key: retain_output_hash(rss_probe(probe, [elf], rss_n, timeout=120))
                          for key, elf in arms}
                assert sample["v167"]["output_sha256"] == sample["v168"]["output_sha256"], name
                samples.append(sample)
            row["rss_samples"] = samples
            from benchmark import summarize
            row["rss"] = summarize([item["v168"]["peak_rss_kib"] / item["v167"]["peak_rss_kib"]
                                     for item in samples], 1.10, False)
        result["cases"][name] = row
        save(args.output / "results.json", result)
        print(name, {key: row[key] for key in ("cpu", "rss") if key in row}, flush=True)
    result["after"] = condition()
    save(args.output / "results.json", result)


if __name__ == "__main__":
    main()
