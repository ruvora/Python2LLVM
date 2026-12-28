"""Resolve V168 regressions with a single predeclared A/A then A/B batch."""
import argparse
import math
import os
from pathlib import Path

from benchmark import save
from measure_v166_relative import read, sha
from measure_v167_resolution import BATCH_FLOOR_NS, ENVIRONMENT, condition, measure
from measure_v169_relative import plan_cases


PAIRS = 16
TARGET_NS = 250_000_000


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("audit", type=Path)
    parser.add_argument("prior", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cpu", type=int, required=True)
    args = parser.parse_args()

    root = Path.cwd()
    release = root / "target/native-v168/final-stabilization/release-review/release-evidence.json"
    audit, prior = read(args.audit), read(args.prior)
    cases = {}
    for name, spec in plan_cases(read(release), audit, root).items():
        row = prior["cases"][name]
        if row.get("cpu", {}).get("verdict") != "MEASUREMENT_UNRESOLVED":
            continue
        assert row["approved_sha256"] == spec["elf"]["approved_sha256"]
        baseline_ns = row["baseline_invocation_median_ns"]
        assert baseline_ns > 0
        repeats = max(spec["groups"], math.ceil(TARGET_NS / baseline_ns))
        cases[name] = {"input": spec["input"], "groups": repeats + repeats % 2, "elf": spec["elf"]}

    allowed = os.sched_getaffinity(0)
    assert allowed == {args.cpu}, "launch the measurement container with this one CPU"
    os.environ.clear()
    os.environ.update(ENVIRONMENT)
    args.output.mkdir(parents=True, exist_ok=False)
    protocol = {"cases": cases, "cpu": args.cpu, "pairs": PAIRS,
                "target_ns": TARGET_NS, "floor_ns_per_arm": BATCH_FLOOR_NS,
                "individual_floor_ns": None,
                "cpu_threshold": 1.05, "aa_lower_limit": 1 / 1.05,
                "environment": ENVIRONMENT, "prior_sha256": sha(args.prior),
                "audit_sha256": sha(args.audit), "release_evidence_sha256": sha(release),
                "script_sha256": sha(Path(__file__)),
                "pair_order": "alternate arm order and zero/full input order on each independent invocation"}
    save(args.output / "protocol.json", protocol)
    results = {"protocol_sha256": sha(args.output / "protocol.json"), "before": condition(), "cases": {}}
    for name, spec in cases.items():
        destination = args.output / name
        destination.mkdir(parents=True)
        baseline = Path(spec["elf"]["baseline"])
        candidate = Path(spec["elf"]["candidate"])
        assert sha(baseline) == spec["elf"]["approved_sha256"]
        assert sha(candidate) == spec["elf"]["candidate_sha256"]
        row = {"cpu": {"verdict": "MEASUREMENT_UNRESOLVED"}}
        aa = measure(baseline, baseline, spec["input"], spec["groups"], None, "aa", pair_count=PAIRS)
        save(destination / "aa.json", aa)
        row.update(aa=aa["cpu"], aa_sha256=sha(destination / "aa.json"))
        if aa["cpu"]["verdict"] == "PASS":
            ab = measure(baseline, candidate, spec["input"], spec["groups"], None, "ab", pair_count=PAIRS)
            save(destination / "ab.json", ab)
            row.update(cpu=ab["cpu"], ab_sha256=sha(destination / "ab.json"))
        results["cases"][name] = row
        results["after"] = condition()
        save(args.output / "results.json", results)
        print(name, row["aa"], row["cpu"], flush=True)


if __name__ == "__main__":
    main()
